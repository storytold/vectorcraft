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

/// A damaged entry can lead to bytes that pass for the directory of a readable face and are part of
/// another one's data. They are left alone.
#[test]
fn a_directory_in_the_data_of_another_face_is_left_alone() {
    let font = pair_kerning_font().unwrap();
    let len = 12 + 16 * usize::from(u16::from_be_bytes([font[4], font[5]]));
    // Room between the first two faces for a directory, and for the table its last record names when
    // that ends in the version number of the second face.
    let whole = collection(&[[&font[..], &vec![0; len + 0x1_0000]].concat(), font.clone(), font.clone()]);
    let entry = |i: usize| u32::from_be_bytes(whole[12 + 4 * i..16 + 4 * i].try_into().unwrap()) as usize;
    let (first, second) = (entry(0), entry(1));
    let hmtx = {
        let face = skrifa::FontRef::from_index(&whole, 0).unwrap();
        let records = face.table_directory.table_records();
        records.iter().find(|record| record.tag() == skrifa::Tag::new(b"hmtx")).unwrap().offset() as usize
    };
    // The first face's tables out of order.
    let directory = reversed(&whole[first..first + len]);
    for (what, at) in [("a table", hmtx), ("a header", second + 4 - len), ("a directory", second - 16)] {
        let mut file = whole.clone();
        // What would lie past the start of the second face is that face's own.
        let end = (at + len).min(second);
        file[at..end].copy_from_slice(&directory[..end - at]);
        // Where the third face's directory starts.
        file[20..24].copy_from_slice(&(at as u32).to_be_bytes());
        let damaged = skrifa::FontRef::from_index(&file, 2).unwrap();
        assert!(damaged.table_data(skrifa::Tag::new(b"cmap")).is_some(), "{what}");
        assert!(!crate::table_order::in_order(&damaged), "{what}");
        let mut copy = file.clone();
        crate::table_order::sort(&mut copy, &file);
        assert!(copy == file, "{what}");
    }
}

/// The same with a damaged entry that leads into the header of the collection: into the places of
/// its faces, or into the signature fields that follow them in version 2.
#[test]
fn a_directory_in_the_header_of_a_collection_is_left_alone() {
    let mut font = pair_kerning_font().unwrap();
    let len = 12 + 16 * usize::from(u16::from_be_bytes([font[4], font[5]]));
    // The header, the places of two faces, the damaged directory and the font.
    let base = 12 + 8 + len;
    for record in font[12..len].as_chunks_mut::<16>().0 {
        let offset = u32::from_be_bytes(record[8..12].try_into().unwrap()) + base as u32;
        record[8..12].copy_from_slice(&offset.to_be_bytes());
    }
    // Every word of the directory counts as a place, or only the three before its records.
    for (version, places) in [(1_u16, 2 + len / 4), (2, 2 + 3)] {
        let words = [u32::from(version) << 16, places as u32, base as u32, 20];
        let header = [&b"ttcf"[..], words.map(u32::to_be_bytes).as_flattened()].concat();
        let file = [&header[..], &reversed(&font[..len]), &font].concat();
        let damaged = skrifa::FontRef::from_index(&file, 1).unwrap();
        assert!(damaged.table_data(skrifa::Tag::new(b"cmap")).is_some(), "version {version}");
        assert!(!crate::table_order::in_order(&damaged), "version {version}");
        let mut copy = file.clone();
        crate::table_order::sort(&mut copy, &file);
        assert!(copy == file, "version {version}");
    }
}

/// A table without bytes, or one that runs past the end of the file, holds nothing to keep, also when
/// it is said to start inside the directory.
#[test]
fn a_table_without_readable_bytes_does_not_keep_a_directory_out_of_order() {
    let font = reversed(&pair_kerning_font().unwrap());
    for length in [0, font.len() as u32] {
        let mut font = font.clone();
        let post = font[12..].as_chunks_mut::<16>().0.iter_mut().find(|record| record.starts_with(b"post")).unwrap();
        // The offset 16 is inside the first record.
        post[8..].copy_from_slice([16, length].map(u32::to_be_bytes).as_flattened());
        let mut copy = font.clone();
        crate::table_order::sort(&mut copy, &font);
        assert!(crate::table_order::in_order(&skrifa::FontRef::new(&copy).unwrap()), "{length} bytes");
    }
}
