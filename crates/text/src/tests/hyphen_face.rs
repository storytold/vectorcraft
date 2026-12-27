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
