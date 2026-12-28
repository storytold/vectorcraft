//! Fonts whose table directory is out of order (#16037).

use kurbo::Point;
use vectorcraft_doc::{CharStyle, TextObject};

use super::sysfonts::collection;
use crate::test_fonts::{PAIR_KERNING_FAMILY, pair_kerning_font};
use crate::*;

/// `font` with the records of its table directory in reverse order.
fn reversed(font: &[u8]) -> Vec<u8> {
    let mut font = font.to_vec();
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    font[12..12 + 16 * count].as_chunks_mut::<16>().0.reverse();
    font
}

fn db(font: &[u8]) -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(font.to_vec()), 1);
    db
}

/// The glyphs of `text` in the test font and their advances, with automatic (`None`) or manual kerning.
fn glyphs(db: &FontDb, text: &str, kerning: Option<f64>) -> Vec<(u32, f64)> {
    let style = CharStyle { font_family: PAIR_KERNING_FAMILY.into(), size: 100.0, kerning, ..CharStyle::default() };
    layout(db, &TextObject::point(Point::ZERO, text, style)).glyphs.iter().map(|g| (g.gid, g.advance)).collect()
}

#[test]
fn text_is_set_as_with_the_tables_in_order() {
    let font = pair_kerning_font().unwrap();
    let in_order = glyphs(&db(&font), "AVo", None);
    assert_ne!(in_order, glyphs(&db(&font), "AVo", Some(0.0)), "the font kerns A-V");
    for file in [reversed(&font), collection(&[reversed(&font)])] {
        let db = db(&file);
        assert_eq!(glyphs(&db, "AVo", None), in_order);
        let face = db.face(PAIR_KERNING_FAMILY, "Regular").unwrap();
        assert_eq!(face.file_data(), file, "the face keeps the font's own bytes");
    }
}

#[test]
fn a_subset_is_the_same_as_with_the_tables_in_order() {
    let font = pair_kerning_font().unwrap();
    let subset = |file: &[u8]| {
        let embedded = db(file).face(PAIR_KERNING_FAMILY, "Regular").unwrap().embed(&['A', 'V']).unwrap();
        assert!(embedded.subset);
        embedded.data
    };
    let in_order = subset(&font);
    for file in [reversed(&font), collection(&[reversed(&font)])] {
        assert_eq!(subset(&file), in_order);
    }
}
