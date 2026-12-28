//! Fonts whose table directory is out of order (#16037).

use kurbo::Point;
use vectorcraft_doc::{CharStyle, TextObject};

use super::sysfonts::collection;
use crate::test_fonts::{PAIR_KERNING_FAMILY, RAISED_PAIR_FAMILY, pair_kerning_font, raised_pair_font};
use crate::*;

/// `font` with the records of its table directory in reverse order.
fn reversed(font: &[u8]) -> Vec<u8> {
    let mut font = font.to_vec();
    let count = usize::from(u16::from_be_bytes([font[4], font[5]]));
    font[12..12 + 16 * count].as_chunks_mut::<16>().0.reverse();
    font
}

fn db(file: &[u8]) -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    assert!(db.add_font(file.to_vec()) > 0);
    db
}

/// Files with a font whose tables are out of order: the font's family, the file and the font with
/// its tables in order.
fn out_of_order() -> [(&'static str, Vec<u8>, Vec<u8>); 2] {
    let (font, second) = (pair_kerning_font().unwrap(), raised_pair_font().unwrap());
    [(PAIR_KERNING_FAMILY, reversed(&font), font.clone()), (RAISED_PAIR_FAMILY, collection(&[font, reversed(&second)]), second)]
}

/// The glyphs of a kerned text in `family` and their advances, with automatic (`None`) or manual kerning.
fn glyphs(db: &FontDb, family: &str, kerning: Option<f64>) -> Vec<(u32, f64)> {
    let style = CharStyle { font_family: family.into(), size: 100.0, kerning, ..CharStyle::default() };
    layout(db, &TextObject::point(Point::ZERO, "AVo", style)).glyphs.iter().map(|g| (g.gid, g.advance)).collect()
}

#[test]
fn text_is_set_as_with_the_tables_in_order() {
    for (family, file, font) in out_of_order() {
        let in_order = glyphs(&db(&font), family, None);
        assert_ne!(in_order, glyphs(&db(&font), family, Some(0.0)), "{family} kerns A-V");
        let db = db(&file);
        assert_eq!(glyphs(&db, family, None), in_order, "{family}");
        let face = db.face(family, "Regular").unwrap();
        assert_eq!(face.file_data(), file, "the face keeps the font's own bytes");
    }
}

#[test]
fn a_subset_is_the_same_as_with_the_tables_in_order() {
    for (family, file, font) in out_of_order() {
        let subset = |file: &[u8]| {
            let embedded = db(file).face(family, "Regular").unwrap().embed(&['A', 'V']).unwrap();
            assert!(embedded.subset, "{family}");
            embedded.data
        };
        assert_eq!(subset(&file), subset(&font), "{family}");
    }
}

/// A damaged entry of a collection that leads to a table of a readable face changes nothing there,
/// although the reader takes the table for a font.
#[test]
fn a_damaged_entry_leaves_the_tables_of_a_readable_face_alone() {
    let font = pair_kerning_font().unwrap();
    let mut file = collection(&[reversed(&font), font.clone()]);
    let gpos = {
        let readable = skrifa::FontRef::from_index(&file, 0).unwrap();
        let records = readable.table_directory.table_records();
        records.iter().find(|record| record.tag() == skrifa::Tag::new(b"GPOS")).unwrap().offset()
    };
    // Where the second face's directory starts.
    file[16..20].copy_from_slice(&gpos.to_be_bytes());
    assert!(skrifa::FontRef::from_index(&file, 1).is_ok());
    assert_eq!(glyphs(&db(&file), PAIR_KERNING_FAMILY, None), glyphs(&db(&font), PAIR_KERNING_FAMILY, None));
}

/// Two directories that share a part, of which one must be damaged, are both left alone.
#[test]
fn directories_that_overlap_are_left_alone() {
    let font = pair_kerning_font().unwrap();
    let tables = u16::from_be_bytes([font[4], font[5]]);
    // The header of a directory 16 bytes ahead of the second face's, which runs on into that one.
    let ahead = [&[0, 1, 0, 0][..], &(tables + 1).to_be_bytes(), &[0; 10]].concat();
    let mut file = collection(&[[&font[..], &ahead].concat(), reversed(&font), font.clone()]);
    let second = u32::from_be_bytes(file[16..20].try_into().unwrap());
    // Where the third face's directory starts.
    file[20..24].copy_from_slice(&(second - 16).to_be_bytes());
    let damaged = skrifa::FontRef::from_index(&file, 2).unwrap();
    assert!(damaged.table_data(skrifa::Tag::new(b"cmap")).is_some());
    let mut copy = file.clone();
    crate::table_order::sort(&mut copy, &file);
    assert!(copy == file);
}
