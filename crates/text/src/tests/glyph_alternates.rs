//! A feature with a value (`salt=2`) on some characters of an Arabic word: the font's alternate
//! for them, with the word shaped once so that every other letter keeps its joining form and the
//! letters still touch. Read from a font built in code (and, when it is installed, the owner's
//! Kufi Murabba PIIIX).

use kurbo::Point;
use vectorcraft_doc::{CharStyle, TextRun};

use crate::test_fonts::{
    JOINING_ALTERNATES_FAMILY, JOINING_LETTERS, SYMBOL_CODES, joining_alternates_font, remapped_source_sans, source_sans_gid, symbol_map_font,
};
use crate::*;

const BEH: &str = "\u{0628}";
const TEH: &str = "\u{062A}";
const NOON: &str = "\u{0646}";

fn db() -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(joining_alternates_font().expect("the test font builds"));
    db
}

fn style(family: &str, features: &[&str]) -> CharStyle {
    CharStyle { font_family: family.into(), size: 100.0, features: features.iter().map(|f| f.to_string()).collect(), ..CharStyle::default() }
}

/// `text` as one text object in `family`, each piece with its own features.
fn set(db: &FontDb, family: &str, pieces: &[(&str, &[&str])]) -> Vec<PositionedGlyph> {
    let mut text = TextObject::point(Point::ZERO, "", style(family, &[]));
    text.runs = pieces.iter().map(|(t, features)| TextRun { text: t.to_string(), style: style(family, features), inline: None }).collect();
    // In reading order of the characters, whichever way the line runs.
    let mut glyphs = layout(db, &text).glyphs;
    glyphs.sort_by_key(|g| g.byte);
    glyphs
}

fn joined(db: &FontDb, pieces: &[(&str, &[&str])]) -> Vec<PositionedGlyph> {
    set(db, JOINING_ALTERNATES_FAMILY, pieces)
}

fn gids(glyphs: &[PositionedGlyph]) -> Vec<u32> {
    glyphs.iter().map(|g| g.gid).collect()
}

fn g(c: char) -> u32 {
    u32::from(source_sans_gid(c).expect("a Source Sans glyph"))
}

/// The gap between each glyph and the next along the line, whichever way the line runs: 0 when the
/// letters touch.
fn gaps(glyphs: &[PositionedGlyph]) -> Vec<f64> {
    // `origin` is the pen position at the glyph's left edge, also in right-to-left text.
    let mut spans: Vec<(f64, f64)> = glyphs.iter().map(|g| (g.origin.x, g.origin.x + g.advance)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    spans.windows(2).map(|w| w[1].0 - w[0].1).collect()
}

/// Beh, teh, noon: initial, medial and final in one word, teh drawn with `features`.
fn word(db: &FontDb, teh_features: &[&str]) -> Vec<PositionedGlyph> {
    joined(db, &[(BEH, &[]), (TEH, teh_features), (NOON, &[])])
}

/// The Symbol font for Windows draws U+00B5 with the glyph of code B5, which is another sign. The glyph
/// of the sign itself has the code of the font's own encoding.
#[test]
fn a_symbol_font_has_the_glyph_of_a_sign_at_its_own_code() {
    let db = FontDb::with_font_dirs(vec![]);
    for (family, postscript) in [("Symbol One", "SymbolMT"), ("Symbol Two", "Symbol,Two"), ("Coded Pi", "CodedPi-Regular")] {
        let font = symbol_map_font(family, postscript, SYMBOL_CODES).expect("the test font builds");
        assert_eq!(db.add_font(font), 1, "{family}");
    }
    let few = symbol_map_font("Symbol Few", "Symbol,Few", &[(0xB5, 'p'), (0x31, '1'), (0xD2, 'R'), (0xE3, 'G')]).expect("the test font builds");
    assert_eq!(db.add_font(few), 1);
    let characters = [('µ', 'µ'), ('m', 'm'), ('®', 'R'), ('\u{F8E8}', 'S')];
    let unicode = remapped_source_sans("Symbol Unicode", "Symbol,Unicode", &characters).expect("the test font builds");
    assert_eq!(db.add_font(unicode), 1);

    let signs = [('¬', 's', 'N'), ('®', 't', 'R'), ('©', 'u', 'C'), ('µ', 'p', 'M'), ('×', 'q', 'X'), ('÷', 'r', 'D')];
    for family in ["Symbol One", "Symbol Two"] {
        let face = db.face(family, "Regular").expect("the font is there");
        for (c, mapped, own) in signs {
            assert_eq!(symbol_sign_of(c), Some(c));
            let choice = face.symbol_sign(c);
            assert_eq!(choice.as_ref().map(|choice| (choice.ch, choice.gid)), Some((c, g(own))), "{family} {c}");
            // Typed text has the glyph of the character map, and text with the choice that of the sign.
            let mut text = TextObject::point(Point::ZERO, &c.to_string(), style(family, &[]));
            assert_eq!(gids(&layout(&db, &text).glyphs), [g(mapped)], "{family} {c}");
            text.runs[0].style.glyph_alternate = choice;
            assert_eq!(gids(&layout(&db, &text).glyphs), [g(own)], "{family} {c}");
        }
        // The serif and sans serif forms of a sign have glyphs of their own.
        for (form, sign, own) in [
            ('™', '™', 'T'),
            ('\u{F6DA}', '®', 'R'),
            ('\u{F6D9}', '©', 'C'),
            ('\u{F6DB}', '™', 'T'),
            ('\u{F8E8}', '®', 'S'),
            ('\u{F8E9}', '©', 'G'),
            ('\u{F8EA}', '™', 'W'),
        ] {
            assert_eq!(symbol_sign_of(form), Some(sign));
            let choice = face.symbol_sign(form);
            assert_eq!(choice.as_ref().map(|choice| (choice.ch, choice.gid)), Some((sign, g(own))), "{family} {sign} {own}");
            let mut text = TextObject::point(Point::ZERO, &sign.to_string(), style(family, &[]));
            text.runs[0].style.glyph_alternate = choice;
            assert_eq!(gids(&layout(&db, &text).glyphs), [g(own)], "{family} {sign} {own}");
        }
        // These have the same code in both encodings, or no code in Latin 1.
        for c in ['°', '±', '1', 'm', 'α', '\u{F0B5}'] {
            assert_eq!(symbol_sign_of(c), None, "{c}");
            assert_eq!(face.symbol_sign(c), None, "{family} {c}");
        }
    }
    // Small Caps draws µ as the capital Greek letter, which this font has no glyph for, so that it comes from another font.
    let face = db.face("Symbol One", "Regular").expect("the font is there");
    let mut text = TextObject::point(Point::ZERO, "µ", style("Symbol One", &[]));
    text.runs[0].style.glyph_alternate = face.symbol_sign('µ');
    let drawn = |text: &TextObject| layout(&db, text).glyphs.iter().map(|g| (g.font_id, g.gid)).collect::<Vec<_>>();
    assert_eq!(drawn(&text), [(face.id(), g('M'))]);
    text.runs[0].style.small_caps = Some(70.0);
    let capital = drawn(&text);
    assert_eq!(capital.len(), 1);
    assert_ne!(capital[0].0, face.id());
    assert_ne!(capital[0].1, 0, "a missing glyph");
    // Another font with such a map, a font with a Unicode map, and a font without the sign.
    for family in ["Coded Pi", "Symbol Unicode", "Symbol Few"] {
        let face = db.face(family, "Regular").expect("the font is there");
        assert_ne!(face.glyph_for('µ'), 0, "{family}");
        assert_eq!(face.symbol_sign('µ'), None, "{family}");
    }
    // A Unicode map can have a form of a sign as well. A font without the form has the glyph of another one.
    let choices = |family| {
        let face = db.face(family, "Regular").expect("the font is there");
        ['®', '\u{F8E8}', '©', '\u{F6D9}', '™'].map(|c| face.symbol_sign(c).map(|choice| (choice.ch, choice.gid)))
    };
    assert_eq!(choices("Symbol Unicode"), [None, Some(('®', g('S'))), None, None, None]);
    let (registered, copyright) = (Some(('®', g('R'))), Some(('©', g('G'))));
    assert_eq!(choices("Symbol Few"), [registered, registered, copyright, copyright, None]);
}

/// Without a feature the word is beh initial, teh medial, noon final.
#[test]
fn the_fixture_word_takes_its_joining_forms() {
    let db = db();
    assert_eq!(gids(&joined(&db, &[(&format!("{BEH}{TEH}{NOON}"), &[])])), [g('B'), g('u'), g('M')]);
    assert_eq!(JOINING_LETTERS.len(), 4);
}

/// `salt=N` on the middle letter draws the font's Nth alternate for it, its neighbours keep their
/// initial and final forms (they are not shaped as lone letters), and the letters still touch.
#[test]
fn a_salt_value_on_one_letter_picks_its_alternate_and_keeps_the_word_joined() {
    let db = db();
    let plain = word(&db, &[]);
    assert_eq!(gids(&plain), [g('B'), g('u'), g('M')]);
    let plain_gaps = gaps(&plain);
    assert!(plain_gaps.iter().all(|gap| gap.abs() < 1e-6), "the word's glyphs touch: {plain_gaps:?}");
    for (features, middle) in [(&["salt"][..], 'w'), (&["salt=1"][..], 'w'), (&["salt=2"][..], 'x'), (&["salt=3"][..], 'y')] {
        let glyphs = word(&db, features);
        assert_eq!(gids(&glyphs), [g('B'), g(middle), g('M')], "{features:?}: the alternate between the word's own initial and final forms");
        let gap = gaps(&glyphs);
        assert!(gap.iter().all(|gap| gap.abs() < 1e-6), "{features:?}: the letters touch: {gap:?}");
    }
    // An alternate number the font has no glyph for, and the feature off, draw the default glyph.
    for features in [&["salt=4"][..], &["-salt"][..], &["salt=0"][..], &["salt=2", "-salt"][..], &["ss03"][..]] {
        assert_eq!(gids(&word(&db, features)), [g('B'), g('u'), g('M')], "{features:?}");
    }
    // The last value of a feature wins.
    assert_eq!(gids(&word(&db, &["salt=3", "salt=2"]))[1], g('x'));
    // The font's salt lookup comes before its ss01 lookup, so salt takes the glyph first.
    assert_eq!(gids(&word(&db, &["salt=2", "ss01"]))[1], g('x'));
}

/// A feature on the first or the last letter of the word does not split it either.
#[test]
fn a_feature_on_an_end_letter_does_not_break_the_joining() {
    let db = db();
    for (pieces, expected) in [
        (vec![(BEH, &["salt=2"][..]), (TEH, &[][..]), (NOON, &[][..])], [g('B'), g('u'), g('M')]),
        (vec![(BEH, &[][..]), (TEH, &[][..]), (NOON, &["salt=2"][..])], [g('B'), g('u'), g('M')]),
        (vec![(BEH, &["ss01"][..]), (TEH, &["ss01"][..]), (NOON, &["ss01"][..])], [g('B'), g('w'), g('M')]),
    ] {
        let glyphs = joined(&db, &pieces);
        assert_eq!(gids(&glyphs), expected, "{pieces:?}");
        assert_eq!(gaps(&glyphs).len(), 2, "{pieces:?}");
        assert!(gaps(&glyphs).iter().all(|gap| gap.abs() < 1e-6), "{pieces:?}");
    }
}

/// The alternates of a letter depend on the form it takes where it stands: the final teh has two,
/// the medial teh three, so `salt=3` is an alternate of one and nothing for the other.
#[test]
fn the_alternate_a_value_picks_depends_on_the_letters_position() {
    let db = db();
    let medial = |features: &[&str]| gids(&word(&db, features))[1];
    let final_form = |features: &[&str]| gids(&joined(&db, &[(BEH, &[]), (TEH, features)]))[1];
    assert_eq!((medial(&["salt=3"]), final_form(&["salt=3"])), (g('y'), g('U')), "no third alternate for the final form");
    assert_eq!((medial(&["salt=2"]), final_form(&["salt=2"])), (g('x'), g('X')));
    // A letter alone takes the isolated form's alternate.
    assert_eq!(gids(&joined(&db, &[(TEH, &["salt"])])), [g('E')]);
    assert_eq!(gids(&joined(&db, &[(TEH, &[])])), [g('t')]);
}

/// A run with its own feature next to runs of another style in the word shapes with them: the
/// same glyph ids and places as a word typed in one run, when the feature changes nothing.
#[test]
fn runs_that_differ_only_in_features_shape_as_one_word() {
    let db = db();
    let one_run = joined(&db, &[(&format!("{BEH}{TEH}{NOON}"), &[])]);
    let three_runs = joined(&db, &[(BEH, &[]), (TEH, &["salt=9"]), (NOON, &["-liga"])]);
    assert_eq!(gids(&three_runs), gids(&one_run));
    let (a, b): (Vec<f64>, Vec<f64>) = (one_run.iter().map(|g| g.origin.x).collect(), three_runs.iter().map(|g| g.origin.x).collect());
    assert_eq!(a, b, "the same places");
}

/// Where the owner's Kufi Murabba PIIIX is installed.
const KUFI_FILE: &str = "Library/Fonts/KufiMurabbaPIIIX-Regular.ttf";

/// The owner's Heavy weight of it, the one a final yeh was reported against.
const KUFI_HEAVY_FILE: &str = "Library/Fonts/KufiMurabbaPIIIX-Heavy.ttf";

/// The Kufi Murabba PIIIX of the font's author in a font database of its own, `None` when it is not
/// installed (the test then has nothing to read). When the file is there, a face that does not
/// load is a failure, never a skip.
fn kufi() -> Option<(FontDb, std::sync::Arc<FontFace>)> {
    kufi_weight(KUFI_FILE, "Regular")
}

/// [`kufi`] for the installed file `file` (under the home folder), whose face has style `style`.
fn kufi_weight(file: &str, style: &str) -> Option<(FontDb, std::sync::Arc<FontFace>)> {
    let path = std::path::Path::new(&std::env::var_os("HOME")?).join(file);
    if !path.exists() {
        eprintln!("skipped: {} is not installed", path.display());
        return None;
    }
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{} exists but cannot be read: {e}", path.display()));
    let db = FontDb::with_font_dirs(vec![]);
    let added = db.add_font(bytes);
    assert!(added > 0, "{} exists but no face of it loaded", path.display());
    let face = db.face("Kufi Murabba PIIIX", style).expect("a face");
    assert_eq!((face.family.as_str(), face.style.as_str()), ("Kufi Murabba PIIIX", style), "the installed font's face, not a fallback");
    Some((db, face))
}

/// The word al-Khwarizmi: alef, lam, khah, waw, alef, reh, zain, meem, farsi yeh. The lam, khah and
/// waw join (initial, medial, final); the letters around them do not join forward.
const KHWARIZMI: &str = "الخوارزمی";
/// The medial khah, the middle letter of the joined lam-khah-waw.
const KHAH: usize = 2;

/// The word with `features` on the character `at` only, shaped as one piece (the runs differ only
/// in features), in reading order of the characters.
fn khwarizmi(db: &FontDb, family: &str, at: usize, features: &[&str]) -> Vec<PositionedGlyph> {
    let letters: Vec<char> = KHWARIZMI.chars().collect();
    let part = |r: std::ops::Range<usize>| -> String { letters[r].iter().collect() };
    let (before, middle, after) = (part(0..at), part(at..at + 1), part(at + 1..letters.len()));
    set(db, family, &[(&before, &[]), (&middle, features), (&after, &[])])
}

/// The gap between the drawn outlines of the letters that join (the lam, khah and waw), along the
/// line: 0 when the ink of one reaches the ink of the next. Unlike [`gaps`], which only checks that
/// the pen advances by each glyph's advance, this reads the glyphs drawn.
fn ink_gaps(glyphs: &[PositionedGlyph]) -> Vec<f64> {
    use kurbo::Shape;
    let mut spans: Vec<(f64, f64)> = glyphs[KHAH - 1..=KHAH + 1].iter().map(|g| (g.outline.bounding_box().x0, g.outline.bounding_box().x1)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    spans.windows(2).map(|w| w[1].0 - w[0].1).collect()
}

/// One line of what the shaper made, for a failure message and `--nocapture`.
fn describe(glyphs: &[PositionedGlyph]) -> String {
    glyphs.iter().map(|g| format!("{}@{:.1}+{:.1}", g.gid, g.origin.x, g.advance)).collect::<Vec<_>>().join(" ")
}

/// The Kufi Murabba PIIIX of the font's author, when it is installed: the medial khah of a word
/// takes each of its `salt` alternates, every other letter keeps the glyph it has without one and
/// the letters still touch.
#[test]
fn kufi_murabba_alternates_keep_the_word_joined() {
    let Some((db, face)) = kufi() else { return };
    let family = face.family.clone();
    let plain = khwarizmi(&db, &family, KHAH, &[]);
    assert_eq!(plain.len(), KHWARIZMI.chars().count(), "one glyph for each letter: {}", describe(&plain));
    assert!(gaps(&plain).iter().all(|gap| gap.abs() < 1e-3), "the word joins without a gap: {:?}", gaps(&plain));
    assert!(ink_gaps(&plain).iter().all(|gap| gap.abs() < 1e-3), "the drawn letters touch: {:?}", ink_gaps(&plain));
    let default = plain[KHAH].gid;
    assert_eq!(face.glyph_name(default).as_deref(), Some("khah.medi"), "the khah in the middle of the word takes its medial form");
    let salt =
        face.substitutions(default).into_iter().find(|s| &s.feature == b"salt" && s.glyphs.len() >= 2).expect("the medial khah has salt alternates");
    for (i, alternate) in salt.glyphs.iter().enumerate() {
        let value = format!("salt={}", i + 1);
        let glyphs = khwarizmi(&db, &family, KHAH, &[value.as_str()]);
        assert_eq!(glyphs.len(), plain.len(), "{value}: {}", describe(&glyphs));
        assert_eq!(glyphs[KHAH].gid, *alternate, "{value}: the alternate");
        assert_ne!(glyphs[KHAH].gid, default, "{value}: not the default glyph");
        assert_eq!(face.glyph_name(*alternate), Some(format!("khah.medi.alt{}", i + 1)), "{value}: an alternate of the medial form");
        for (n, (a, b)) in glyphs.iter().zip(&plain).enumerate().filter(|(n, _)| *n != KHAH) {
            assert_eq!(a.gid, b.gid, "{value}: the letter {n} keeps its form: {}", describe(&glyphs));
        }
        assert!(gaps(&glyphs).iter().all(|gap| gap.abs() < 1e-3), "{value}: no gap: {:?}", gaps(&glyphs));
        assert!(ink_gaps(&glyphs).iter().all(|gap| gap.abs() < 1e-3), "{value}: the drawn letters touch: {:?}", ink_gaps(&glyphs));
    }
}

/// The stylistic sets `ss01` to `ss05` on a letter in the middle of a joined group: the glyph the
/// font's set gives its medial form (the default when it has none), the same forms for the others,
/// no gap.
#[test]
fn kufi_murabba_stylistic_sets_on_a_middle_letter_keep_the_word_joined() {
    let Some((db, face)) = kufi() else { return };
    let family = face.family.clone();
    let plain = khwarizmi(&db, &family, KHAH, &[]);
    let default = plain[KHAH].gid;
    let mut changed = 0;
    for set_number in 1..=5 {
        let tag = format!("ss{set_number:02}");
        let wanted = face.substitutions(default).into_iter().find(|s| s.feature == tag.as_bytes() && !s.glyphs.is_empty()).map(|s| s.glyphs[0]);
        let glyphs = khwarizmi(&db, &family, KHAH, &[tag.as_str()]);
        assert_eq!(glyphs.len(), plain.len(), "{tag}: {}", describe(&glyphs));
        assert_eq!(glyphs[KHAH].gid, wanted.unwrap_or(default), "{tag}: the set's glyph for the medial khah");
        changed += usize::from(wanted.is_some_and(|w| w != default));
        for (n, (a, b)) in glyphs.iter().zip(&plain).enumerate().filter(|(n, _)| *n != KHAH) {
            assert_eq!(a.gid, b.gid, "{tag}: the letter {n} keeps its form: {}", describe(&glyphs));
        }
        assert_eq!((gaps(&glyphs).len(), ink_gaps(&glyphs).len()), (plain.len() - 1, 2), "{tag}");
        assert!(gaps(&glyphs).iter().all(|gap| gap.abs() < 1e-3), "{tag}: no gap: {:?}", gaps(&glyphs));
        assert!(ink_gaps(&glyphs).iter().all(|gap| gap.abs() < 1e-3), "{tag}: the drawn letters touch: {:?}", ink_gaps(&glyphs));
    }
    assert!(changed >= 1, "the font has stylistic sets for the medial khah");
}

/// The `GSUB` reader gives the alternate set of each glyph (position in the set = the feature's
/// value), single substitutions, the feature that reaches a glyph, names and the glyph count.
#[test]
fn the_gsub_reader_lists_alternate_sets_singles_and_the_feature_reaching_a_glyph() {
    use crate::{Substitution, SubstitutionKind};
    let db = db();
    let face = db.face(JOINING_ALTERNATES_FAMILY, "Regular").expect("the test face");
    let salt = Substitution { feature: *b"salt", kind: SubstitutionKind::Alternate, glyphs: vec![g('w'), g('x'), g('y')], values: vec![] };
    let ss01 = Substitution { feature: *b"ss01", kind: SubstitutionKind::Single, glyphs: vec![g('w')], values: vec![] };
    assert_eq!(face.substitutions(g('u')), [salt.clone(), ss01.clone()], "salt (an alternate set) before ss01 (a single)");
    assert_eq!(salt.value_for(g('x')), Some(2));
    assert_eq!(salt.value_for(g('u')), None);
    assert_eq!((ss01.value_for(g('w')), ss01.value_for(g('x'))), (Some(1), None));
    // Each form of a letter has its own alternates.
    let sets = |c| face.substitutions(g(c)).iter().map(|s| (s.feature, s.glyphs.len())).collect::<Vec<_>>();
    assert_eq!(sets('U'), [(*b"salt", 2), (*b"ss01", 1)]);
    assert_eq!(sets('t'), [(*b"salt", 1), (*b"ss01", 1)]);
    assert!(sets('B').is_empty() && sets('M').is_empty(), "the initial and final forms of the others have none");
    assert!(face.substitutions(face.glyph_count()).is_empty(), "past the glyphs");
    // The feature that reaches a glyph no character maps: the listed ones first, then positional forms.
    assert_eq!(face.feature_reaching(g('x')), Some(*b"salt"));
    assert_eq!(face.feature_reaching(g('w')), Some(*b"salt"), "salt ranks before ss01");
    assert_eq!(face.feature_reaching(g('B')), Some(*b"init"));
    assert_eq!(face.feature_reaching(g('m')), Some(*b"medi"));
    assert_eq!(face.feature_reaching(g('A')), Some(*b"fina"));
    assert_eq!(face.feature_reaching(g('b')), None, "the isolated form is reached by no feature");
    // Names and the glyph count.
    let bundled = db.face(FALLBACK_FAMILY, "Regular").expect("the bundled face");
    assert_eq!(face.glyph_count(), bundled.glyph_count());
    assert_eq!(face.glyph_name(g('B')).as_deref(), Some("B"));
    assert_eq!(face.glyph_name(face.glyph_count()), None);
    // `alternates` is the same reading, for a character.
    let listed: Vec<([u8; 4], u32)> = face.alternates('\u{062A}').into_iter().map(|a| (a.feature, a.gid)).collect();
    assert_eq!(listed, [(*b"salt", g('E'))], "the isolated teh");
}

/// The alternates of a letter as it stands in its word: the glyph the shaper makes for it there,
/// its alternates, and the feature value that draws each on that letter alone.
#[test]
fn alternates_in_context_list_the_letters_positional_form_and_the_feature_that_draws_each() {
    let db = db();
    let text = |teh: &[&str]| {
        let mut t = TextObject::point(Point::ZERO, "", style(JOINING_ALTERNATES_FAMILY, &[]));
        t.runs = [(BEH, &[][..]), (TEH, teh), (NOON, &[][..])]
            .into_iter()
            .map(|(s, f)| TextRun { text: s.to_string(), style: style(JOINING_ALTERNATES_FAMILY, f), inline: None })
            .collect();
        t
    };
    let teh = BEH.len();
    let found = alternates_in_context(&db, &text(&[]), teh).expect("the medial teh");
    assert_eq!((found.default, found.current), (g('u'), g('u')));
    let listed: Vec<(u32, Option<String>)> = found.alternates.iter().map(|a| (a.gid, a.apply.clone())).collect();
    assert_eq!(
        listed,
        [(g('w'), Some("salt".to_string())), (g('x'), Some("salt=2".to_string())), (g('y'), Some("salt=3".to_string()))],
        "the medial form's three alternates, not the isolated form's one"
    );
    // Drawn with salt=2 now: the default is still the form without it.
    let now = alternates_in_context(&db, &text(&["salt=2"]), teh).expect("the medial teh");
    assert_eq!((now.default, now.current, now.alternates.len()), (g('u'), g('x'), 3));
    // The first and last letters take their own forms.
    let beh = alternates_in_context(&db, &text(&[]), 0).expect("the initial beh");
    assert_eq!((beh.default, beh.alternates.len()), (g('B'), 0));
    let noon = alternates_in_context(&db, &text(&[]), teh + TEH.len()).expect("the final noon");
    assert_eq!((noon.default, noon.alternates.len()), (g('M'), 0));
    assert_eq!(alternates_in_context(&db, &text(&[]), 1), None, "not a character boundary");
    // alternate_changes: the character keeps only the alternate feature it is given.
    let own = |f: &[&str]| f.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(alternate_changes(&own(&["ss01", "salt=2", "dlig", "-ss02"]), Some("salt=3")), ["-ss01", "salt=3"]);
    assert_eq!(alternate_changes(&own(&["ss01", "salt=2", "dlig"]), None), ["-ss01", "-salt"]);
    assert!(alternate_changes(&own(&["salt=2", "dlig"]), Some("salt=2")).is_empty());
    assert_eq!(alternate_changes(&own(&["salt"]), Some("salt=2")), ["salt=2"]);
    assert!(alternate_changes(&own(&["dlig"]), None).is_empty());
    assert!(is_alternate_feature("-ss03") && is_alternate_feature("salt=2") && !is_alternate_feature("dlig") && !is_alternate_feature("titl"));
}

/// A glyph no feature of the style draws is listed without one, and a feature's glyph is found
/// with the feature that draws it.
#[test]
fn a_variant_no_feature_draws_has_no_feature_to_apply() {
    use crate::test_fonts::{alternates_family, alternates_font, unencoded_glyphs};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(alternates_font(true).expect("the test font builds"));
    let [u1, u2, u3, u4] = unencoded_glyphs().expect("unencoded glyphs");
    let face = db.face(alternates_family(true), "Regular").expect("the test face");
    let st = CharStyle { font_family: alternates_family(true).into(), size: 100.0, ..CharStyle::default() };
    let found = alternates_in_context(&db, &TextObject::point(Point::ZERO, "xay", st), 1).expect("the a");
    let apply = |gid: u32| found.alternates.iter().find(|a| a.gid == gid).map(|a| a.apply.clone());
    assert_eq!(found.default, face.glyph_for('a'));
    assert_eq!(apply(u1), Some(Some("swsh=2".to_string())), "swsh before aalt");
    assert_eq!(apply(u2), Some(Some("ss01".to_string())));
    assert_eq!(apply(u3), Some(Some("swsh".to_string())));
    assert_eq!(apply(u4), Some(Some("ss02".to_string())));
    assert_eq!(apply(face.glyph_for('c')), Some(None), "cv01 has no style tag");
    assert!(face.unencoded_glyphs().contains(&u1) && !face.unencoded_glyphs().contains(&face.glyph_for('a')));
}

/// The alternates are listed `aalt` first, then `salt`, the stylistic sets, `swsh` and `cv01`, each
/// glyph once under the first feature that lists it, whichever feature draws it in the text.
#[test]
fn alternates_are_listed_aalt_first_under_the_first_feature_that_lists_them() {
    use crate::test_fonts::{alternates_family, alternates_font, unencoded_glyphs};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(alternates_font(true).expect("the test font builds"));
    let [u1, u2, u3, u4] = unencoded_glyphs().expect("unencoded glyphs");
    let face = db.face(alternates_family(true), "Regular").expect("the test face");
    let st = CharStyle { font_family: alternates_family(true).into(), size: 100.0, ..CharStyle::default() };
    let found = alternates_in_context(&db, &TextObject::point(Point::ZERO, "xay", st), 1).expect("the a");
    let listed: Vec<(u32, [u8; 4], Option<String>)> = found.alternates.iter().map(|a| (a.gid, a.feature, a.apply.clone())).collect();
    let (a, b, c) = (face.glyph_for('a'), face.glyph_for('b'), face.glyph_for('c'));
    assert_eq!(
        listed,
        [
            (a, *b"aalt", Some("aalt".to_string())),
            (u1, *b"aalt", Some("swsh=2".to_string())),
            (b, *b"aalt", Some("salt".to_string())),
            (u2, *b"ss01", Some("ss01".to_string())),
            (u4, *b"ss02", Some("ss02".to_string())),
            (u3, *b"swsh", Some("swsh".to_string())),
            (c, *b"cv01", None),
        ],
        "aalt's set first, with the default glyph it lists; b is aalt's though salt draws it"
    );
}

/// A glyph that more than its character makes (the lam-alef ligature) has no alternates of its own
/// there, though the font substitutes it (`salt`).
#[test]
fn a_ligature_has_no_alternates_in_context() {
    use crate::test_fonts::{LAM_ALEF_SALT, lam_alef_family, lam_alef_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(lam_alef_font(b"rlig").expect("the test font builds"));
    let family = lam_alef_family(b"rlig");
    let face = db.face(family, "Regular").expect("the test face");
    let lam_alef = TextObject::point(Point::ZERO, "\u{0644}\u{0627}", style(family, &[]));
    let ligature = g('H');
    assert_eq!(
        face.substitutions(ligature).iter().map(|s| s.glyphs.clone()).collect::<Vec<_>>(),
        [vec![g(LAM_ALEF_SALT)]],
        "the font gives the ligature an alternate"
    );
    let found = alternates_in_context(&db, &lam_alef, 0).expect("the ligature");
    assert_eq!((found.default, found.current), (ligature, ligature));
    assert!(found.alternates.is_empty(), "{:?}", found.alternates);
    // The lam alone is its own character: it has no alternates because the font gives it none.
    let alone = alternates_in_context(&db, &TextObject::point(Point::ZERO, "\u{0644}", style(family, &[])), 0).expect("the lam");
    assert_eq!(alone.default, g('l'));
}

/// An Arabic letter with a vowel mark is found by its own glyph, not the mark's, and the ligature a
/// feature makes of it and the next letter is offered over the letters and the mark.
#[test]
fn a_letter_with_a_mark_is_offered_its_ligature() {
    use crate::test_fonts::{lam_alef_family, lam_alef_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(lam_alef_font(b"dlig").expect("the test font builds"));
    let text = TextObject::point(Point::ZERO, "\u{0644}\u{064E}\u{0627}", style(lam_alef_family(b"dlig"), &[]));
    let found = alternates_in_context(&db, &text, 0).expect("the lam");
    assert_eq!((found.default, found.current), (g('l'), g('l')));
    let offered: Vec<_> = found.alternates.into_iter().map(|a| (a.gid, a.change)).collect();
    assert_eq!(offered, [(g('H'), Some(FeatureChange { bytes: 0..6, changes: vec!["dlig".to_string()] }))]);
}

/// The glyphs offered are those of the character's own paragraph: the lam-alef ligature is offered
/// in a paragraph whose composer shapes Arabic, and not in one with a Standard composer, which sets
/// it glyph by glyph even with the feature on, whichever of the two comes first.
#[test]
fn a_ligature_is_offered_only_where_the_paragraphs_composer_shapes_the_text() {
    use crate::test_fonts::{lam_alef_family, lam_alef_font};
    use vectorcraft_doc::{Composer, ParaStyle};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(lam_alef_font(b"dlig").expect("the test font builds"));
    let family = lam_alef_family(b"dlig");
    let word = "\u{0644}\u{0627}";
    let second = word.len() + 1;
    for (composers, shaped, unshaped) in
        [([Composer::EveryLine, Composer::StandardEveryLine], 0, second), ([Composer::StandardEveryLine, Composer::EveryLine], second, 0)]
    {
        let text = |features: &[&str]| {
            let mut t = TextObject::point(Point::ZERO, &format!("{word}\n{word}"), style(family, features));
            t.set_paragraph_styles(composers.map(|composer| ParaStyle { composer, ..ParaStyle::default() }).to_vec());
            t
        };
        let offered = |byte| {
            let found = alternates_in_context(&db, &text(&[]), byte).expect("the lam");
            (found.default, found.alternates.into_iter().map(|a| (a.gid, a.change)).collect::<Vec<_>>())
        };
        let change = FeatureChange { bytes: shaped..shaped + word.len(), changes: vec!["dlig".to_string()] };
        assert_eq!(offered(shaped), (g('l'), vec![(g('H'), Some(change))]), "{composers:?}");
        assert_eq!(offered(unshaped), (g('l'), vec![]), "{composers:?}");
        let drawn = layout(&db, &text(&["dlig"])).glyphs;
        let at = |byte| drawn.iter().find(|glyph| glyph.byte == byte && glyph.len > 0).map(|glyph| glyph.gid);
        assert_eq!((at(shaped), at(unshaped)), (Some(g('H')), Some(g('l'))), "{composers:?}: what the feature draws");
    }
}

/// [`crate::test_fonts::substitutions_in_text_font`] in a font database of its own.
fn in_text_db() -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(crate::test_fonts::substitutions_in_text_font().expect("the test font builds"));
    db
}

/// `text` in the font of [`in_text_db`], its characters from byte `start` to `end` with `features`.
fn in_text(text: &str, (start, end): (usize, usize), features: &[&str]) -> TextObject {
    let family = crate::test_fonts::SUBSTITUTIONS_IN_TEXT_FAMILY;
    let mut t = TextObject::point(Point::ZERO, text, style(family, &[]));
    edit::style_range(&mut t.runs, start, end, |st| *st = style(family, features));
    t
}

/// The default glyph of the character at `byte` of `text` and what ligature and contextual
/// substitutions offer for it, as (glyph, feature tag, bytes, changes).
type InText = (u32, Vec<(u32, String, usize, Vec<String>)>);
fn offered_in_text(db: &FontDb, text: &TextObject, byte: usize) -> InText {
    let found = alternates_in_context(db, text, byte).expect("a character");
    let offered = found.alternates.into_iter().map(|a| {
        let change = a.change.expect("found by setting the text");
        (a.gid, a.apply.expect("a feature draws it"), change.bytes.len(), change.changes)
    });
    (found.default, offered.collect())
}

/// The features whose glyphs depend on the text: standard and discretionary ligatures and contextual
/// alternates, then the stylistic sets with a contextual or ligature lookup. A font whose
/// substitutions all replace one glyph has none.
#[test]
fn the_gsub_reader_lists_the_features_that_depend_on_the_text() {
    let face = in_text_db().face(crate::test_fonts::SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
    assert_eq!(face.text_features(), [*b"liga", *b"dlig", *b"calt", *b"ss03", *b"ss04", *b"ss05"]);
    assert!(face.substitutions(g('a')).is_empty(), "the a's glyphs come from contexts alone");
    assert!(db().face(JOINING_ALTERNATES_FAMILY, "Regular").expect("the test face").text_features().is_empty());
}

/// A ligature a feature makes of the character and the next one is offered on its first character,
/// for both characters, and the separate glyph on each character of a ligature that is drawn.
#[test]
fn ligatures_are_alternates_of_their_first_character_and_can_be_taken_apart() {
    let db = in_text_db();
    let offer = |c, tag: &str, len| (g(c), tag.to_string(), len, vec![tag.to_string()]);
    let plain = in_text("fia", (0, 0), &[]);
    assert_eq!(offered_in_text(&db, &plain, 0), (g('f'), vec![offer('W', "dlig", 2)]));
    assert_eq!(offered_in_text(&db, &plain, 1), (g('i'), vec![]), "the i only ends the ligature");
    let joined = in_text("fia", (0, 2), &["dlig"]);
    assert_eq!(offered_in_text(&db, &joined, 0), (g('W'), vec![offer('f', "-dlig", 1)]));
    assert_eq!(offered_in_text(&db, &joined, 1), (g('W'), vec![offer('i', "-dlig", 1)]));
    // The font joins the f and the i first when all three have the feature.
    assert_eq!(offered_in_text(&db, &in_text("jfi", (0, 0), &[]), 0), (g('j'), vec![offer('R', "dlig", 2)]));
    // Standard ligatures are on by default.
    let standard = in_text("cb", (0, 0), &[]);
    assert_eq!(offered_in_text(&db, &standard, 0), (g('V'), vec![offer('c', "-liga", 1)]));
    let apart = in_text("cb", (0, 1), &["-liga"]);
    assert_eq!(offered_in_text(&db, &apart, 0), (g('c'), vec![offer('V', "liga", 2)]));
    // A ligature both features make comes apart with both off.
    let both = in_text("gi", (0, 2), &["dlig"]);
    let off = vec!["-liga".to_string(), "-dlig".to_string()];
    assert_eq!(offered_in_text(&db, &both, 0), (g('T'), vec![(g('g'), "-liga -dlig".into(), 1, off)]));
}

/// The fonts of [`typed_ligatures_font`](crate::test_fonts::typed_ligatures_font) and of one that
/// has a glyph for U+FFFD, and the first one's face.
fn typed_db() -> (FontDb, std::sync::Arc<FontFace>) {
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(crate::test_fonts::typed_ligatures_font(crate::test_fonts::TYPED_LIGATURES_FAMILY).expect("the test font builds"));
    let sign = crate::test_fonts::remapped_source_sans("Unknown Sign Sans", "UnknownSignSans-Regular", &[('\u{FFFD}', 'H')]);
    db.add_font(sign.expect("the test font builds"));
    let face = db.face(crate::test_fonts::TYPED_LIGATURES_FAMILY, "Regular").expect("the test face");
    (db, face)
}

/// A ligature's characters are the ones the font maps to the glyphs it joins, those of a ligature
/// inside it too, after those of characters alone. A ligature of a feature that no text can have on
/// has none, unless another feature shares its lookup. A form of a letter counts as the letter, and
/// an alternate of a ligature as the ligature.
#[test]
fn a_ligatures_characters_are_found_from_its_glyph() {
    let (_, face) = typed_db();
    let texts = |c| face.ligature_texts(g(c)).iter().map(|l| format!("{} {}", l.text, l.features.join(" "))).collect::<Vec<_>>();
    assert_eq!(texts('W'), ["/m5 calt"]);
    assert_eq!(texts('V'), ["vv dlig", "/m5x calt"]);
    assert_eq!(texts('Q'), ["qx dlig"]);
    assert_eq!(texts('R'), ["\u{5D0}\u{5D1} liga"], "hlig has the lookup too");
    assert_eq!(texts('J'), ["jk calt"]);
    assert!(texts('T').is_empty(), "no style has a tag for hlig");
    assert!(texts('B').is_empty(), "a single substitution");
}

/// An invalid alternate slot does not renumber a later valid glyph in discovery or spelling.
#[test]
fn alternate_values_keep_their_slots_after_an_invalid_glyph() {
    let (_, face) = typed_db();
    let substitutions = face.substitutions(g('W'));
    assert_eq!(substitutions.len(), 1);
    assert_eq!(substitutions[0].glyphs, [g('E')]);
    assert_eq!(substitutions[0].value_for(g('E')), Some(2));
    let spellings = face.ligature_texts(g('E'));
    assert_eq!(spellings.len(), 1);
    assert_eq!(spellings[0].features, ["calt", "salt=2"]);
}

/// A feature that lists no alternates keeps the value that gives the ligature's component, and text
/// with those features is drawn with the ligature.
#[test]
fn a_spelling_keeps_the_value_of_a_feature_without_listed_alternates() {
    let (db, face) = typed_db();
    assert!(face.substitutions(g('g')).is_empty(), "sups lists no alternates");
    let spellings = face.ligature_texts(g('3'));
    assert_eq!(spellings.len(), 1);
    assert_eq!((spellings[0].text.as_str(), &spellings[0].features[..]), ("gg", &["dlig".to_string(), "sups=2".to_string()][..]));
    let family = crate::test_fonts::TYPED_LIGATURES_FAMILY;
    let drawn = |features: &[&str]| glyph_drawn_at(&db, &TextObject::point(Point::ZERO, "gg", style(family, features)), 0);
    assert_eq!(drawn(&["dlig", "sups=2"]), Some((face.id(), g('3'), 0..2)));
    assert_eq!(drawn(&["dlig", "sups"]), Some((face.id(), g('1'), 0..1)));
}

/// A glyph from a split is discoverable but cannot stand for the entire original character.
#[test]
fn a_ligature_of_one_fragment_has_no_spelling_from_the_split() {
    let (_, face) = typed_db();
    assert_eq!(face.feature_reaching(g('K')), Some(*b"calt"));
    assert_eq!(face.feature_reaching(g('Z')), Some(*b"calt"));
    assert!(face.ligature_texts(g('Z')).is_empty());
}

/// Context lookup traversal skips a missing rule set and visits a cyclic lookup only once.
#[test]
fn a_context_rule_set_with_a_cycle_still_finds_its_ligature() {
    let (_, face) = typed_db();
    let contextual = face.ligature_texts(g('U'));
    assert_eq!(contextual.len(), 1);
    assert_eq!(contextual[0].text, "rt");
    let direct = face.ligature_texts(g('W'));
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0].text, "/m5");
}

/// A mapped component offers both spellings, with the ordinary character or the expansion of a
/// compatibility ligature character first.
#[test]
fn a_mapped_ligature_component_also_offers_its_expansion() {
    let (_, face) = typed_db();
    let texts = |c| face.ligature_texts(g(c)).iter().map(|l| l.text.as_str()).collect::<Vec<_>>();
    assert_eq!(face.glyph_for('\u{FB00}'), g('F'));
    assert_eq!(texts('G'), ["ffi", "\u{FB00}i"]);
    assert_eq!(face.glyph_for('0'), g('L'));
    assert_eq!(texts('I'), ["0i", "lli"]);
}

/// Ligature spellings use the first usable origin while glyph discovery keeps the first origin.
#[test]
fn a_ligature_component_uses_the_first_usable_origin() {
    let (_, face) = typed_db();
    assert_eq!(face.feature_reaching(g('B')), Some(*b"hist"));
    let origin = face.glyph_origin(g('B')).expect("the historical form");
    assert_eq!(origin.ch, 'e');
    assert_eq!(origin.features, [*b"hist"]);
    let texts = face.ligature_texts(g('C'));
    assert_eq!(texts.len(), 1);
    assert_eq!(texts[0].text, "bb");
    assert_eq!(texts[0].features, ["dlig", "smcp"]);
}

/// A U+FFFD that the font has no glyph for is drawn in the font with the glyph chosen for it, not in
/// another font, and does not count as one the font lacks.
#[test]
fn a_chosen_glyph_needs_no_glyph_of_its_character() {
    let (db, face) = typed_db();
    let family = crate::test_fonts::TYPED_LIGATURES_FAMILY;
    let mut text = TextObject::point(Point::ZERO, "a\u{FFFD}b", style(family, &[]));
    let lacking = |text: &TextObject| undrawn_in_text(text, |st| db.style_face(st));
    let plain = glyph_drawn_at(&db, &text, 1).expect("a glyph");
    assert_ne!(plain.0, face.id(), "another font has a glyph for it");
    assert_eq!(lacking(&text), ['\u{FFFD}']);
    edit::style_range(&mut text.runs, 1, 4, |st| st.glyph_alternate = Some(face.choice('\u{FFFD}', g('S'))));
    assert_eq!(glyph_drawn_at(&db, &text, 1), Some((face.id(), g('S'), 1..4)));
    assert!(lacking(&text).is_empty());
    // The rest of a run that starts with it is read as before.
    let chosen = text.runs.iter().find(|r| r.style.glyph_alternate.is_some()).expect("the choice").style.clone();
    assert_eq!(lacking(&TextObject::point(Point::ZERO, "\u{FFFD}a\u{FFFD}", chosen)), ['\u{FFFD}'], "the second one");
    // Another version of the font does not draw the choice.
    edit::style_range(&mut text.runs, 1, 4, |st| {
        if let Some(choice) = &mut st.glyph_alternate {
            choice.version = "Version 2.000".into();
        }
    });
    assert_eq!(glyph_drawn_at(&db, &text, 1), Some(plain));
}

/// The glyph of a character outside its frame keeps the context of its paragraph across spaces.
#[test]
fn a_glyph_outside_its_frame_is_found() {
    use kurbo::Shape;
    let (db, face) = typed_db();
    let mut text = TextObject::point(Point::ZERO, "a\nx/m5 p u", style(crate::test_fonts::TYPED_LIGATURES_FAMILY, &[]));
    let frame = craft_geom::PathData::from_bezpath(&kurbo::Rect::new(0.0, 0.0, 400.0, 160.0).to_path(0.1));
    text.kind = vectorcraft_doc::TextKind::Area { frame };
    let laid_out = layout(&db, &text).glyphs;
    assert!(!laid_out.is_empty());
    assert!(laid_out.iter().all(|glyph| glyph.byte < 2), "the second line is outside the frame");
    assert_eq!(glyph_drawn_at(&db, &text, 3), Some((face.id(), g('W'), 3..6)));
    assert_eq!(glyph_drawn_at(&db, &text, 9), Some((face.id(), g('P'), 7..10)));
    assert_eq!(alternates_in_context(&db, &text, 9).map(|a| a.current), Some(g('u')));
    text.runs.clear();
    assert_eq!(glyph_drawn_at(&db, &text, 3), None);
}

/// A letter drawn with its mark as two glyphs has no one glyph that draws it.
#[test]
fn a_letter_with_a_mark_has_no_one_glyph() {
    let (db, _) = typed_db();
    let text = TextObject::point(Point::ZERO, "ax\u{301}", style(FALLBACK_FAMILY, &[]));
    assert_eq!(layout(&db, &text).glyphs.len(), 3, "a, x and the mark");
    assert_eq!(glyph_drawn_at(&db, &text, 0).map(|d| d.1), Some(g('a')));
    assert_eq!(glyph_drawn_at(&db, &text, 1), None);
}

/// The characters of a ligature that `dlig` makes keep their stylistic set, and a character with a
/// mark on it is taken out of a ligature together with the mark.
#[test]
fn a_change_keeps_stylistic_sets_and_takes_marks_with_the_character() {
    let db = in_text_db();
    let joined = in_text("fia", (0, 3), &["ss03"]);
    assert_eq!(offered_in_text(&db, &joined, 0).1, vec![(g('W'), "dlig".to_string(), 2, vec!["dlig".to_string()])]);
    // In a longer word than the part that is looked at, the bytes are still those of the text.
    let long = format!("{}fi{}", "o".repeat(40), "o".repeat(40));
    let found = alternates_in_context(&db, &in_text(&long, (0, 0), &[]), 40).expect("the f");
    let change = found.alternates.first().and_then(|a| a.change.clone());
    assert_eq!(change, Some(FeatureChange { bytes: 40..42, changes: vec!["dlig".to_string()] }));
    // No single character is `b` with an acute, so the mark stays a glyph of its own.
    let marked = in_text("cb\u{301}", (0, 0), &[]);
    assert_eq!(offered_in_text(&db, &marked, 1), (g('V'), vec![(g('b'), "-liga".to_string(), 3, vec!["-liga".to_string()])]));
}

/// A letter with a combining mark has the letter's alternates. Where a ligature joins the two, each
/// alternate is offered with a change that takes the ligature apart, and drawing it leaves the mark
/// a glyph of its own. An alternate of the joined glyph that no feature of a style draws is not
/// offered, since a glyph choice would draw the mark a second time.
#[test]
fn a_letter_joined_with_its_mark_is_offered_the_letters_alternates() {
    let db = in_text_db();
    // No single character is `q` or `h` with an acute.
    let word = "q\u{301}";
    let joined = in_text(word, (0, 0), &[]);
    let salt = vec!["-liga".to_string(), "salt".to_string()];
    let offered = vec![(g('S'), "-liga salt".to_string(), 3, salt), (g('q'), "-liga".to_string(), 3, vec!["-liga".to_string()])];
    assert_eq!(offered_in_text(&db, &joined, 0), (g('Q'), offered));
    let glyphs = layout(&db, &in_text(word, (0, 3), &["-liga", "salt"])).glyphs;
    assert_eq!(gids(&glyphs), [g('S'), g('\u{301}')], "the change draws the alternate and the mark");
    // With the ligature off already, the alternate needs its own feature alone.
    let offer = |c, tag: &str| (g(c), tag.to_string(), 3, vec![tag.to_string()]);
    assert_eq!(offered_in_text(&db, &in_text(word, (0, 3), &["-liga"]), 0), (g('q'), vec![offer('S', "salt"), offer('Q', "liga")]));
    // A ligature with the mark that both features make comes apart with both off.
    let both = in_text("h\u{301}", (0, 3), &["dlig"]);
    let off = vec!["-liga".to_string(), "-dlig".to_string()];
    assert_eq!(offered_in_text(&db, &both, 0), (g('H'), vec![(g('h'), "-liga -dlig".to_string(), 3, off)]));
}

/// A stylistic set's ligature is not the default glyph of its characters: from each of them, the
/// change back to the separate glyphs turns the set off on both. With no such feature on there is
/// nothing to change back.
#[test]
fn a_stylistic_sets_ligature_is_reset_on_all_its_characters() {
    let db = in_text_db();
    let joined = in_text("xdi", (1, 3), &["ss04"]);
    let reset = Some(FeatureChange { bytes: 1..3, changes: vec!["-ss04".to_string()] });
    let d = alternates_in_context(&db, &joined, 1).expect("the d");
    assert_eq!((d.default, d.current, d.reset), (g('d'), g('U'), reset.clone()));
    let i = alternates_in_context(&db, &joined, 2).expect("the i");
    assert_eq!((i.default, i.current, i.reset), (g('i'), g('U'), reset.clone()));
    // Another alternate feature of the characters stays when it does not draw the glyph.
    let more = in_text("xdi", (1, 3), &["ss03", "ss04"]);
    assert_eq!(alternates_in_context(&db, &more, 1).expect("the d").reset, reset);
    assert_eq!(alternates_in_context(&db, &in_text("xdi", (0, 0), &[]), 1).expect("the d").reset, None);
    // Where two features of the d keep its default glyph from being drawn, both go. Another set stays,
    // on the d too or on the i alone.
    let changes = vec!["-ss04".to_string(), "-ss05".to_string()];
    let reset = Some(FeatureChange { bytes: 1..3, changes });
    for on_d in [&["ss04", "ss05"][..], &["ss03", "ss04", "ss05"]] {
        let mut two = in_text("ydi", (1, 3), on_d);
        edit::style_range(&mut two.runs, 2, 3, |st| st.features = vec!["ss03".to_string(), "ss04".to_string()]);
        let d = alternates_in_context(&db, &two, 1).expect("the d");
        assert_eq!((d.default, d.current, d.reset), (g('d'), g('U'), reset.clone()), "{on_d:?}");
    }
}

/// One character drawn with an alternate is changed back by turning off the set that draws it alone:
/// another set on it stays on.
#[test]
fn a_single_characters_reset_keeps_its_other_sets() {
    let db = in_text_db();
    let d = alternates_in_context(&db, &in_text("ydi", (1, 2), &["ss03", "ss05"]), 1).expect("the d");
    let reset = Some(FeatureChange { bytes: 1..2, changes: vec!["-ss05".to_string()] });
    assert_eq!((d.default, d.current, d.reset), (g('d'), g('G'), reset));
    // Where only a glyph choice hides the default glyph, every set stays on.
    let face = db.face(crate::test_fonts::SUBSTITUTIONS_IN_TEXT_FAMILY, "Regular").expect("the test face");
    for sets in [&["ss03"][..], &["ss03", "ss04"]] {
        let mut chosen = in_text("xd", (1, 2), sets);
        edit::style_range(&mut chosen.runs, 1, 2, |st| st.glyph_alternate = Some(face.choice('d', g('G'))));
        let d = alternates_in_context(&db, &chosen, 1).expect("the d");
        let reset = Some(FeatureChange { bytes: 1..2, changes: vec![] });
        assert_eq!((d.default, d.current, d.reset), (g('d'), g('G'), reset), "{sets:?}");
    }
}

/// A style that lists as many features as shaping reads is offered a ligature all the same: the
/// change is tried on the entries that shaping uses, as it is applied.
#[test]
fn a_full_list_of_features_is_offered_a_ligature() {
    let db = in_text_db();
    let full = in_text("fi", (0, 2), &["tnum"; crate::MAX_STYLE_FEATURES]);
    assert_eq!(offered_in_text(&db, &full, 0), (g('f'), vec![(g('W'), "dlig".to_string(), 2, vec!["dlig".to_string()])]));
    let listed = |tags: &[&str]| crate::shaped_features(&tags.iter().map(|t| t.to_string()).collect::<Vec<_>>());
    assert_eq!(listed(&["ss01", "tnum", "zzzz", "-ss01", "clig"]), ["tnum", "-ss01", "clig"]);
}

/// The glyphs of contextual lookups are offered where the context matches: each value of a
/// stylistic set that draws another glyph (its first can give the default one, or several a glyph
/// that is offered already), and for contextual alternates the form without them and back.
#[test]
fn contextual_substitutions_are_alternates_where_the_context_matches() {
    let db = in_text_db();
    let offer = |c, tag: &str| (g(c), tag.to_string(), 1, vec![tag.to_string()]);
    let set = in_text("ax", (0, 0), &[]);
    assert_eq!(offered_in_text(&db, &set, 0), (g('a'), vec![offer('D', "ss03=2"), offer('E', "ss03=3"), offer('F', "ss05=4")]));
    assert_eq!(offered_in_text(&db, &in_text("ay", (0, 0), &[]), 0), (g('a'), vec![]), "no context matches");
    let contextual = in_text("ab", (0, 0), &[]);
    assert_eq!(offered_in_text(&db, &contextual, 0), (g('C'), vec![offer('a', "-calt")]));
    let off = in_text("ab", (0, 1), &["-calt"]);
    assert_eq!(offered_in_text(&db, &off, 0), (g('a'), vec![offer('C', "calt")]));
    // Another alternate feature of the character is turned off with the change.
    let salt = in_text("ax", (0, 1), &["salt"]);
    assert_eq!(offered_in_text(&db, &salt, 0).1[0], (g('D'), "ss03=2".into(), 1, vec!["-salt".to_string(), "ss03=2".to_string()]));
}

/// A word is shaped as one piece (to 256 characters each side of the selected one), the selected
/// character found in it by its offset: a letter deep in a long word and the letters next to a
/// space, a line feed or a line separator each get the form their place in their own word gives.
#[test]
fn the_probe_finds_the_character_in_its_word_across_a_long_word_and_breaks() {
    let db = db();
    let text = |s: &str| TextObject::point(Point::ZERO, s, style(JOINING_ALTERNATES_FAMILY, &[]));
    let default_of = |t: &TextObject, byte: usize| {
        let found = alternates_in_context(&db, t, byte).expect("a character");
        (found.default, found.alternates.len())
    };
    // 700 letters: beh, 698 teh, noon. Each is found at its own offset, 300 of them past the
    // 256 characters either side that are shaped.
    let long = text(&format!("{BEH}{}{NOON}", TEH.repeat(698)));
    assert_eq!(default_of(&long, 0), (g('B'), 0), "the first letter is initial");
    assert_eq!(default_of(&long, 2 * 300), (g('u'), 3), "a medial teh deep in the word, with its alternates");
    assert_eq!(default_of(&long, 2 * 699), (g('M'), 0), "the last letter is final");
    // Two words: the break leaves each its own initial and final letters. The teh before the break
    // ends its word (final) and the one after starts the next (initial), not medial.
    for brk in [" ", "\n", "\u{2028}", "\u{2029}"] {
        let two = text(&format!("{BEH}{TEH}{brk}{TEH}{NOON}"));
        let after = 2 * 2 + brk.len();
        assert_eq!(default_of(&two, 2), (g('U'), 2), "{brk:?}: final teh before the break, with its two alternates");
        assert_eq!(default_of(&two, after), (g('T'), 0), "{brk:?}: initial teh after it");
        assert_eq!(default_of(&two, after + 2), (g('M'), 0), "{brk:?}: the noon after it is final");
    }
}

/// A word of alternates longer than the candidates tried (512) leaves the features after it
/// untried: `aalt`'s 512 values use them all, so `salt`'s glyph is listed but no feature is applied
/// for it. Values that leave no glyph at all count too.
#[test]
fn the_candidates_tried_are_capped() {
    use crate::test_fonts::{CAPPED_CANDIDATES_FAMILY, capped_candidates_font};
    let listed = |emptied, text, byte| {
        let db = FontDb::with_font_dirs(vec![]);
        db.add_font(capped_candidates_font(emptied).expect("the test font builds"));
        let text = TextObject::point(Point::ZERO, text, style(CAPPED_CANDIDATES_FAMILY, &[]));
        let found = alternates_in_context(&db, &text, byte).expect("the a");
        found.alternates.into_iter().map(|a| (a.gid, a.apply)).collect::<Vec<_>>()
    };
    assert_eq!(listed(false, "xay", 1), [(g('b'), Some("aalt".to_string())), (g('c'), None)]);
    let emptied = listed(true, "a", 0);
    assert!(emptied.contains(&(g('c'), None)), "{emptied:?}");
}

/// The trials for ligatures and contextual forms end at 256: of 20 stylistic sets that each give
/// the `a` 16 glyphs, the first 16 use them all, and the swash after the sets is not found. A
/// character the sets give nothing is offered it.
#[test]
fn the_trials_for_contextual_forms_are_capped() {
    use crate::test_fonts::{LIMITED_SEARCH_FAMILY, LIMITED_SEARCH_FIRST, layouts_on_this_thread, limited_search_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(limited_search_font().expect("the test font builds"));
    let text = |s: &str| TextObject::point(Point::ZERO, s, style(LIMITED_SEARCH_FAMILY, &[]));
    let before = layouts_on_this_thread();
    let found = alternates_in_context(&db, &text("xa"), 1).expect("the a");
    let layouts = layouts_on_this_thread() - before;
    // The trials, and up to seven settings for the glyph drawn now, the default one and the reset.
    assert!((256..=263).contains(&layouts), "{layouts}");
    let first = u32::from(LIMITED_SEARCH_FIRST);
    let listed: Vec<u32> = found.alternates.iter().map(|a| a.gid).collect();
    assert_eq!(listed, (first..first + 256).collect::<Vec<_>>());
    assert_eq!(found.alternates.last().and_then(|a| a.apply.as_deref()), Some("ss16=16"));
    assert_eq!(offered_in_text(&db, &text("xc"), 1), (g('c'), vec![(g('W'), "swsh".to_string(), 1, vec!["swsh".to_string()])]));
}

/// A contextual form is looked for among the 32 characters on each side of the selected one: a form
/// that needs the 32nd is offered, and one that needs the 33rd is not, though the feature draws it.
#[test]
fn a_contextual_form_is_looked_for_in_the_characters_near_the_selected_one() {
    use crate::test_fonts::{LIMITED_SEARCH_FAMILY, limited_search_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(limited_search_font().expect("the test font builds"));
    for between in [31, 32] {
        let o = "o".repeat(between);
        for (word, byte) in [(format!("e{o}x"), 0), (format!("x{o}e"), 1 + between)] {
            let mut text = TextObject::point(Point::ZERO, word.as_str(), style(LIMITED_SEARCH_FAMILY, &[]));
            let near = if between == 31 { vec![(g('D'), "swsh".to_string(), 1, vec!["swsh".to_string()])] } else { vec![] };
            assert_eq!(offered_in_text(&db, &text, byte), (g('e'), near), "{word}");
            edit::style_range(&mut text.runs, byte, byte + 1, |st| st.features = vec!["swsh".to_string()]);
            let drawn: Vec<u32> = layout(&db, &text).glyphs.iter().filter(|glyph| glyph.byte == byte).map(|glyph| glyph.gid).collect();
            assert_eq!(drawn, [g('D')], "the font draws it in {word}");
        }
    }
}

/// Where a vowel sign is drawn before its consonant, the first glyph of the two is the sign's: what
/// ligatures make of that glyph is not offered for the consonant.
#[test]
fn a_consonant_drawn_after_its_vowel_sign_is_not_offered_the_signs_ligature() {
    use crate::test_fonts::{MATRA_FAMILY, matra_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(matra_font().expect("the test font builds"));
    let ki = |features: &[&str]| TextObject::point(Point::ZERO, "\u{0915}\u{093F}", style(MATRA_FAMILY, features));
    let drawn = |text: &TextObject| layout(&db, text).glyphs.iter().map(|glyph| glyph.gid).collect::<Vec<_>>();
    assert_eq!(drawn(&ki(&[])), [g('i'), g('a')], "the sign, then the consonant");
    assert_eq!(drawn(&ki(&["ss01"])), [g('U')], "the font joins them");
    let found = alternates_in_context(&db, &ki(&[]), 0).expect("the consonant");
    assert_eq!((found.default, found.alternates), (g('i'), vec![]));
}

/// A feature on a one-byte character (Latin) reaches that character: the range of a feature is
/// its source bytes, and harfrust applies a range `a..b` to clusters `a..b - 1` unless the end is
/// inclusive, which would leave a one-byte character out.
#[test]
fn a_feature_on_a_one_byte_character_reaches_it() {
    use crate::test_fonts::{alternates_family, alternates_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(alternates_font(true).expect("the test font builds"));
    let face = db.face(alternates_family(true), "Regular").expect("the test face");
    let st = |features: &[&str]| style(alternates_family(true), features);
    let mut text = TextObject::point(Point::ZERO, "", st(&[]));
    text.runs = vec![
        TextRun { text: "x".into(), style: st(&[]), inline: None },
        TextRun { text: "a".into(), style: st(&["salt"]), inline: None },
        TextRun { text: "y".into(), style: st(&[]), inline: None },
    ];
    let gids: Vec<u32> = layout(&db, &text).glyphs.iter().map(|g| g.gid).collect();
    assert_eq!(gids, [face.glyph_for('x'), face.glyph_for('b'), face.glyph_for('y')], "salt draws b for the a alone");
}

/// The owner's Kufi Murabba PIIIX Heavy, with the final letter of al-Khwarizmi as Persian yeh
/// (U+06CC), Arabic yeh (U+064A) or alef maksura (U+0649): in each the letter takes its own final
/// form, the byte offset of the last character finds its alternates, `salt` to `salt=6` draw them
/// on that letter alone with the rest of the word and its joining untouched, and the glyph an
/// alternate is (`yehfarsi.fina.alt2`) is traced back to its letter and its place in the word.
#[test]
fn kufi_murabba_heavy_final_letters_alternates_belong_to_their_letter() {
    let Some((db, face)) = kufi_weight(KUFI_HEAVY_FILE, "Heavy") else { return };
    let family = face.family.clone();
    for (letter, base) in [('\u{06CC}', "yehfarsi"), ('\u{064A}', "yeh"), ('\u{0649}', "alefmaksura")] {
        let head: String = KHWARIZMI.chars().take(KHWARIZMI.chars().count() - 1).collect();
        let word = format!("{head}{letter}");
        let last = word.len() - letter.len_utf8();
        let letter = letter.to_string();
        let plain = set(&db, &family, &[(&head, &[]), (&letter, &[])]);
        assert_eq!(plain.len(), KHWARIZMI.chars().count(), "{base}: one glyph for each letter: {}", describe(&plain));
        assert_eq!(face.glyph_name(plain[plain.len() - 1].gid), Some(format!("{base}.fina")), "{base}: the letter ends the word in its final form");
        let mut text = TextObject::point(Point::ZERO, "", style(&family, &[]));
        text.runs = vec![TextRun { text: word.clone(), style: style(&family, &[]), inline: None }];
        let found = alternates_in_context(&db, &text, last).expect("the final letter");
        assert_eq!((found.default, found.current), (plain[plain.len() - 1].gid, plain[plain.len() - 1].gid), "{base}");
        assert_eq!(found.alternates.len(), 6, "{base}: the six alternates of the final form");
        for (n, a) in found.alternates.iter().enumerate() {
            let tag = if n == 0 { "salt".to_string() } else { format!("salt={}", n + 1) };
            assert_eq!(a.apply.as_deref(), Some(tag.as_str()), "{base}: the feature that draws alternate {}", n + 1);
            assert_eq!(face.glyph_name(a.gid), Some(format!("{base}.fina.alt{}", n + 1)), "{base}");
            let glyphs = set(&db, &family, &[(&head, &[]), (&letter, &[tag.as_str()])]);
            assert_eq!(glyphs.len(), plain.len(), "{base} {tag}: {}", describe(&glyphs));
            assert_eq!(glyphs[glyphs.len() - 1].gid, a.gid, "{base} {tag}: the alternate");
            assert!(
                glyphs.iter().zip(&plain).take(plain.len() - 1).all(|(x, y)| x.gid == y.gid),
                "{base} {tag}: the rest of the word keeps its forms"
            );
            let origin = face.glyph_origin(a.gid).expect("the alternate comes from a letter");
            assert_eq!(origin.ch.to_string(), letter, "{base}: {} is a form of its own letter", face.glyph_name(a.gid).unwrap_or_default());
            assert_eq!(origin.position(), Some(JoiningPosition::Final), "{base}: and of its end of a word");
        }
    }
    // Glyph 820 of the owner's file is yehfarsi.fina.alt2: Persian yeh's, at the end of a word.
    let g820 = face.glyph_origin(820).expect("glyph 820 comes from a letter");
    assert_eq!((face.glyph_name(820).as_deref(), g820.ch, g820.position()), (Some("yehfarsi.fina.alt2"), '\u{06CC}', Some(JoiningPosition::Final)));
}
