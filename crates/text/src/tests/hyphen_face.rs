//! The hyphen at the end of a line that breaks inside a word, in type whose font has no hyphen.

use craft_geom::PathData;
use kurbo::{Affine, Point, Rect, Shape};
use vectorcraft_doc::{CharStyle, Composer, Justify, TextKind, TextObject};

use crate::test_fonts::{blank_soft_hyphen_font, limited_font};
use crate::*;

/// Lines that break inside a word in a font without a hyphen end with the fallback font's hyphen at
/// the size of the type, within the frame; in a font that has one they end with its own.
#[test]
fn a_font_without_a_hyphen_takes_the_fallback_fonts() {
    const POSTSCRIPT: &str = "HyphenTest-Regular";
    for (family, font, own) in [
        ("Nohyphen Sans", limited_font("Nohyphen Sans", POSTSCRIPT, "internatolz "), false),
        ("Blank Hyphen Sans", blank_soft_hyphen_font("Blank Hyphen Sans", POSTSCRIPT, "internatolz "), false),
        ("Hyphen Sans", limited_font("Hyphen Sans", POSTSCRIPT, "internatolz -"), true),
    ] {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(font.expect("the test font builds")), 1);
        let face = db.face(if own { family } else { FALLBACK_FAMILY }, "Regular").unwrap();
        let gid = face.glyph_for('-');
        assert_ne!(gid, 0);
        let advance = face.advance(gid) * 20.0 / face.units_per_em();
        for composer in [Composer::SingleLine, Composer::EveryLine] {
            let style = CharStyle { font_family: family.into(), size: 20.0, ..CharStyle::default() };
            let mut t = TextObject::point(Point::ZERO, "internationalization internationalization", style);
            t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 120.0, 300.0).to_path(0.1)) };
            t.xf = Affine::IDENTITY;
            t.para.hyphenate = true;
            t.para.composer = composer;
            let lay = layout(&db, &t);
            let hyphens: Vec<_> = lay.glyphs.iter().filter(|g| g.len == 0).collect();
            assert!(!hyphens.is_empty(), "{family} {composer:?}: a word breaks: {:?}", lay.lines);
            for g in hyphens {
                assert_eq!((g.font_id, g.gid), (face.id(), gid), "{family} {composer:?}");
                assert!((g.advance - advance).abs() < 1e-6, "{family} {composer:?}: {} against {advance}", g.advance);
                assert!(!g.outline.elements().is_empty(), "{family} {composer:?}: the hyphen is drawn");
                assert!(g.origin.x + g.advance <= 120.0 + 1e-6, "{family} {composer:?}: the hyphen ends at {}", g.origin.x + g.advance);
            }
        }
    }
}

/// The hyphen after turned letters, automatic or soft, takes a turned cell as they do, and the
/// underline stays along the line.
#[test]
fn a_hyphen_and_an_underline_follow_turned_letters() {
    let db = crate::tests::db();
    for text in ["internationalization internationalization", "international\u{ad}ization"] {
        let style = CharStyle { size: 20.0, rotation: 90.0, underline: true, ..CharStyle::default() };
        let mut t = TextObject::point(Point::ZERO, text, style);
        t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 290.0, 300.0).to_path(0.1)) };
        t.xf = Affine::IDENTITY;
        t.para.hyphenate = !text.contains('\u{ad}');
        let lay = layout(db, &t);
        let hyphen = lay.glyphs.iter().find(|g| g.len == 0).expect("a word breaks");
        assert!((hyphen.advance - 20.0).abs() < 1e-6, "a quarter turn takes one em: {}", hyphen.advance);
        assert!(((hyphen.xf * hyphen.turn_center).x - hyphen.origin.x - 10.0).abs() < 1e-6, "the hyphen turns in the middle of its cell");
        let face = db.face_by_id(hyphen.font_id).unwrap();
        let (offset, thickness) = face.underline;
        let bar = decorations(&lay, db, &t)[0].1.bounding_box();
        let top = lay.lines[0].baseline - offset * 20.0 / face.units_per_em();
        assert!((bar.y0 - top).abs() < 1e-6 && (bar.height() - thickness * 20.0 / face.units_per_em()).abs() < 1e-6, "{bar:?}");
    }
}

/// In a font without a space, a line still ends at a soft hyphen, with the hyphen drawn, and the
/// characters beside a soft hyphen keep their widths, left to right and right to left.
#[test]
fn a_soft_hyphen_in_a_font_without_a_space_keeps_its_place() {
    use crate::test_fonts::{RIGHT_TO_LEFT_OPTICAL_FAMILY, right_to_left_optical_font};
    const FAMILY: &str = "Spaceless Sans";
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(limited_font(FAMILY, "SpacelessSans-Regular", "internatolz-").expect("the test font builds")), 1);
    assert_eq!(db.add_font(right_to_left_optical_font().expect("the test font builds")), 1);
    let point = |family: &str, text: &str| {
        let style = CharStyle { font_family: family.into(), size: 20.0, ..CharStyle::default() };
        TextObject::point(Point::ZERO, text, style)
    };
    let mut t = point(FAMILY, "internation\u{AD}alization");
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 120.0, 300.0).to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    t.para.hyphenate = false;
    for composer in [Composer::SingleLine, Composer::EveryLine] {
        t.para.composer = composer;
        let lay = layout(&db, &t);
        assert_eq!(lay.lines[0].end, "internation\u{AD}".len(), "{composer:?}: {:?}", lay.lines);
        assert_eq!(lay.glyphs.iter().filter(|g| g.len == 0 && g.gid != 0).count(), 1, "{composer:?}: one hyphen is drawn");
    }
    for (family, hyphenated, plain) in [
        (FAMILY, "\u{AD}lone", "lone"),
        (FAMILY, "lo\u{AD}\u{AD}ne", "lone"),
        (FAMILY, "lone\u{AD}", "lone"),
        (RIGHT_TO_LEFT_OPTICAL_FAMILY, "א\u{AD}ב", "אב"),
        (RIGHT_TO_LEFT_OPTICAL_FAMILY, "אב\u{AD}", "אב"),
    ] {
        // The glyph and advance of each character that is drawn, in drawing order.
        let drawn = |text: &str| -> Vec<(u32, f64)> {
            let lay = layout(&db, &point(family, text));
            lay.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| (g.gid, g.advance)).collect()
        };
        assert_eq!(drawn(plain).len(), plain.chars().count(), "{plain}");
        assert_eq!(drawn(hyphenated), drawn(plain), "{hyphenated:?}");
    }
}

/// A centered line that ends at a soft hyphen with no room for the hyphen is aligned without the
/// tracking after its last letter, in a font that has a hyphen too.
#[test]
fn a_soft_hyphen_without_room_for_its_hyphen_leaves_the_tracking_out_of_an_aligned_line() {
    const FAMILY: &str = "Hyphen Sans";
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(limited_font(FAMILY, "HyphenTest-Regular", "internatolz -").expect("the test font builds")), 1);
    let style = CharStyle { font_family: FAMILY.into(), size: 20.0, tracking: 25.0, ..CharStyle::default() };
    let word = &layout(&db, &TextObject::point(Point::ZERO, "inter", style.clone())).lines[0];
    // Room for "inter" and 2 pt more: the hyphen is 6.22 pt wide and the "n" after it 10.94 pt.
    let width = word.x1 - word.x0 + 2.0;
    let mut t = TextObject::point(Point::ZERO, "inter\u{AD}national", style);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 300.0).to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    t.para.hyphenate = false;
    t.para.justify = Justify::Center;
    t.para.composer = Composer::SingleLine;
    let lay = layout(&db, &t);
    let line = &lay.lines[0];
    assert_eq!(line.end, "inter\u{AD}".len(), "the line ends at the soft hyphen: {:?}", lay.lines);
    assert!(!lay.glyphs.iter().any(|g| g.len == 0), "no hyphen is drawn");
    // 25/1000 of a 20 pt em.
    assert!((line.trailing - 0.5).abs() < 1e-9, "{}", line.trailing);
    let center = (line.x0 + line.x1 - line.trailing) * 0.5;
    assert!((center - width * 0.5).abs() < 1e-6, "the letters are centered at {center} in {width}");
}

/// A soft hyphen that draws no hyphen before the spaces a centered line wraps at, before a forced
/// line break or at a paragraph's end is not the line's last character: the line is aligned without
/// the tracking after the letter before it, as the line without the soft hyphen is.
#[test]
fn a_soft_hyphen_at_the_end_of_an_aligned_line_is_not_its_last_character() {
    const FAMILY: &str = "Hyphen Sans";
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(limited_font(FAMILY, "HyphenTest-Regular", "internatolz -").expect("the test font builds")), 1);
    let style = CharStyle { font_family: FAMILY.into(), size: 20.0, tracking: 25.0, ..CharStyle::default() };
    let word = &layout(&db, &TextObject::point(Point::ZERO, "inter", style.clone())).lines[0];
    // Room for "inter" and less than a letter more.
    let width = word.x1 - word.x0 + 2.0;
    let first = |text: &str| {
        let mut t = TextObject::point(Point::ZERO, text, style.clone());
        t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 300.0).to_path(0.1)) };
        t.xf = Affine::IDENTITY;
        t.para.hyphenate = false;
        t.para.justify = Justify::Center;
        t.para.composer = Composer::SingleLine;
        let line = layout(&db, &t).lines[0].clone();
        (line.end, line.x0, line.trailing)
    };
    for (hyphenated, plain) in [
        ("inter\u{AD} national", "inter national"),
        ("inter\u{AD}\u{AD} national", "inter national"),
        ("inter\u{AD}\u{2028}national", "inter\u{2028}national"),
        ("inter\u{AD}\nnational", "inter\nnational"),
        ("inter\u{AD}", "inter"),
    ] {
        let ((end, x0, trailing), (plain_end, plain_x0, plain_trailing)) = (first(hyphenated), first(plain));
        let soft = hyphenated.len() - plain.len();
        assert_eq!(end, plain_end + soft, "{hyphenated:?}: the first line ends where the one without soft hyphens does");
        // 25/1000 of a 20 pt em.
        assert!((trailing - 0.5).abs() < 1e-9 && (plain_trailing - 0.5).abs() < 1e-9, "{hyphenated:?}: {trailing} and {plain_trailing}");
        assert!((x0 - plain_x0).abs() < 1e-6, "{hyphenated:?}: {x0} against {plain_x0}");
    }
}
