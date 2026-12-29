//! Kerning from a `kern` table whose pairs are out of order (#13847, #15995).

use std::sync::Arc;

use kurbo::Point;
use skrifa::MetadataProvider;
use vectorcraft_doc::{CharStyle, TextObject};
use write_fonts::FontBuilder;
use write_fonts::types::Tag;

use super::sysfonts::collection;
use crate::test_fonts::{VARIABLE_FAMILY, name_table, no_pair_kerning_font, pair_kerning_font, variable_font};
use crate::*;

const FAMILY: &str = "Kern Order Sans";

/// Kerning pairs in the order their glyphs have in the test font.
const PAIRS: [(char, char, i16); 4] = [('A', 'V', -80), ('L', 'T', -90), ('T', 'o', -70), ('V', 'A', -60)];

/// [`PAIRS`] out of order. A binary search of this list that starts at L-T finds L-T and V-A, and
/// misses T-o and A-V. The shaper's own search of it would find A-V and miss L-T.
const UNSORTED: [(char, char, i16); 4] = [PAIRS[2], PAIRS[1], PAIRS[0], PAIRS[3]];

fn reversed() -> Vec<(char, char, i16)> {
    PAIRS.iter().rev().copied().collect()
}

/// Which header a `kern` table and its one subtable have.
#[derive(Clone, Copy)]
enum Header {
    OpenType,
    Apple,
}

/// A `kern` table with one list of `pairs`, in the order given, for `font`'s glyphs.
fn kern_table(font: &[u8], header: Header, pairs: &[(char, char, i16)]) -> Vec<u8> {
    let charmap = skrifa::FontRef::new(font).unwrap().charmap();
    let gid = |c| charmap.map(c).unwrap().to_u32() as u16;
    let words = |words: &[u16]| words.iter().flat_map(|w| w.to_be_bytes()).collect::<Vec<u8>>();
    let len = pairs.len() as u16;
    let mut table = match header {
        // Version 0, one table; then its version, length and coverage (horizontal, format 0).
        Header::OpenType => words(&[0, 1, 0, 14 + 6 * len, 1]),
        // Version 1.0, one table; then its length, coverage (horizontal, format 0) and tuple index.
        Header::Apple => words(&[1, 0, 0, 1, 0, 16 + 6 * len, 0, 0]),
    };
    // The pair count, and the binary search fields, which readers work out for themselves.
    table.extend(words(&[len, 0, 0, 0]));
    for (left, right, value) in pairs {
        table.extend(words(&[gid(*left), gid(*right), *value as u16]));
    }
    table
}

/// `font` as family `family` with `kern` as its `kern` table.
fn with_kern(font: &[u8], family: &str, kern: Vec<u8>) -> Vec<u8> {
    let name = name_table(&[(1, family), (2, "Regular"), (4, family), (6, "KernOrder-Regular")]).unwrap();
    with_tables(font, [(b"name", name), (b"kern", kern)])
}

/// `font` with `tables` in place of its own.
fn with_tables<const N: usize>(font: &[u8], tables: [(&[u8; 4], Vec<u8>); N]) -> Vec<u8> {
    let font = skrifa::FontRef::new(font).unwrap();
    let mut builder = FontBuilder::new();
    for (tag, table) in tables {
        builder.add_raw(Tag::new(tag), table);
    }
    for record in font.table_directory.table_records() {
        let tag = Tag::new(&record.tag().to_be_bytes());
        if !builder.contains(tag) {
            builder.add_raw(tag, font.table_data(record.tag()).unwrap().as_bytes());
        }
    }
    builder.build()
}

/// A font kerned by a `kern` table alone, with `pairs` in the order given.
fn kerned(header: Header, pairs: &[(char, char, i16)]) -> Vec<u8> {
    let font = no_pair_kerning_font().unwrap();
    with_kern(&font, FAMILY, kern_table(&font, header, pairs))
}

fn db(font: Vec<u8>) -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    assert!(db.add_font(font) > 0);
    db
}

fn face(db: &FontDb, family: &str) -> Arc<FontFace> {
    let face = db.face(family, "Regular").unwrap();
    assert_eq!(face.family, family);
    face
}

/// The width of `text` at 100 pt in `family`, with automatic (`None`) or manual kerning.
fn width(db: &FontDb, family: &str, text: &str, kerning: Option<f64>) -> f64 {
    let style = CharStyle { font_family: family.into(), size: 100.0, kerning, ..CharStyle::default() };
    layout(db, &TextObject::point(Point::ZERO, text, style)).glyphs.iter().map(|g| g.advance).sum()
}

#[test]
fn pairs_out_of_order_kern_when_a_binary_search_finds_them() {
    for header in [Header::OpenType, Header::Apple] {
        let font = kerned(header, &UNSORTED);
        let sorted = db(kerned(header, &PAIRS));
        let kerning = |db: &FontDb, text| width(db, FAMILY, text, None) - width(db, FAMILY, text, Some(0.0));
        // As a font file, and as a font stored deflated in the program.
        for unsorted in [db(font.clone()), super::packed::db_with(super::packed::pack(&font))] {
            for text in ["LT", "VA"] {
                assert!(kerning(&unsorted, text) < 0.0, "{text} is found");
                assert_eq!(kerning(&unsorted, text), kerning(&sorted, text), "{text} has the table's value");
            }
            for text in ["AV", "To"] {
                assert!(kerning(&sorted, text) < 0.0, "{text} is kerned from a sorted table");
                assert_eq!(kerning(&unsorted, text), 0.0, "{text} is missed");
            }
            assert_eq!(face(&unsorted, FAMILY).file_data(), font, "the face keeps the font's own bytes for embedding");
        }
    }
}

#[test]
fn a_font_with_its_pairs_in_order_is_shaped_from_its_own_bytes() {
    let db = db(kerned(Header::OpenType, &PAIRS));
    let face = face(&db, FAMILY);
    assert!(std::ptr::eq(face.hb().unwrap().data().as_bytes(), face.file_data()));
}

#[test]
fn a_pair_listed_twice_takes_its_first_value() {
    let av = |pairs: &[_]| width(&db(kerned(Header::OpenType, pairs)), FAMILY, "AV", None);
    assert_ne!(av(&[('A', 'V', -80)]), av(&[('A', 'V', -20)]));
    for (first, second) in [(-80, -20), (-20, -80)] {
        let one = av(&[('A', 'V', first)]);
        let apart = av(&[('V', 'A', -60), ('A', 'V', first), ('L', 'T', -90), ('A', 'V', second)]);
        assert_eq!(apart, one, "{first} before {second}, out of order");
        let in_order = av(&[('A', 'V', first), ('A', 'V', second)]);
        assert_eq!(in_order, one, "{first} before {second}, in order");
    }
}

#[test]
fn a_kern_table_cut_short_leaves_text_unkerned() {
    let font = no_pair_kerning_font().unwrap();
    for header in [Header::OpenType, Header::Apple] {
        let table = kern_table(&font, header, &reversed());
        // Inside the table's header, the subtable's, the pair count's and the pairs.
        for len in [0, 3, 9, 17, table.len() - 1] {
            let db = db(with_kern(&font, FAMILY, table[..len].to_vec()));
            assert_eq!(width(&db, FAMILY, "AV", None), width(&db, FAMILY, "AV", Some(0.0)), "{len} bytes");
        }
    }
}

#[test]
fn a_font_that_kerns_with_gpos_keeps_that_kerning() {
    let font = pair_kerning_font().unwrap();
    let shaped = |pairs: &[(char, char, i16)]| {
        let db = db(with_kern(&font, FAMILY, kern_table(&font, Header::OpenType, pairs)));
        ["AV", "LT"].map(|text| (width(&db, FAMILY, text, None), width(&db, FAMILY, text, Some(0.0))))
    };
    let [av, lt] = shaped(&reversed());
    assert_eq!([av, lt], shaped(&PAIRS));
    assert!(av.0 < av.1, "GPOS kerns A-V");
    assert_eq!(lt.0, lt.1, "GPOS has no L-T pair, and the kern table's is not used");
}

#[test]
fn instances_of_a_variable_font_share_one_sorted_copy() {
    let font = variable_font().unwrap();
    let kern = kern_table(&font, Header::OpenType, &reversed());
    let db = db(with_tables(&font, [(b"kern", kern)]));
    let [regular, bold] = ["Regular", "Bold"].map(|style| db.face(VARIABLE_FAMILY, style).unwrap());
    assert_ne!(regular.id(), bold.id());
    let shaped_from = regular.hb().unwrap().data().as_bytes();
    assert!(!std::ptr::eq(shaped_from, regular.file_data()));
    assert!(std::ptr::eq(shaped_from, bold.hb().unwrap().data().as_bytes()));
}

#[test]
fn faces_of_a_collection_share_one_sorted_copy() {
    let font = no_pair_kerning_font().unwrap();
    let member = |family, pairs: &[_]| with_kern(&font, family, kern_table(&font, Header::OpenType, pairs));
    let file = collection(&[member("Kern First", &PAIRS), member("Kern Second", &UNSORTED), member("Kern Third", &UNSORTED)]);
    let db = db(file);
    let expected = width(&db, "Kern First", "LTVA", None);
    assert!(expected < width(&db, "Kern First", "LTVA", Some(0.0)));
    for family in ["Kern Second", "Kern Third"] {
        assert_eq!(width(&db, family, "LTVA", None), expected, "{family}");
    }
    let (second, third) = (face(&db, "Kern Second"), face(&db, "Kern Third"));
    assert!(std::ptr::eq(second.hb().unwrap().data().as_bytes(), third.hb().unwrap().data().as_bytes()));
}
