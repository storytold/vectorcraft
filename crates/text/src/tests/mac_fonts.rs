//! Fonts whose only character table is a Macintosh one, as older Mac fonts have (#13858).

use skrifa::MetadataProvider;
use vectorcraft_doc::CharStyle;

use super::{point, style};
use crate::test_fonts::{MacTables, mac_family, mac_font, with_fs_type};
use crate::*;

/// The face of [`mac_font`] with `tables`, in `db`.
fn mac_face(db: &FontDb, tables: MacTables) -> std::sync::Arc<FontFace> {
    assert_eq!(db.add_font(mac_font(tables).expect("the Mac test font builds")), 1, "{tables:?}");
    db.face(mac_family(tables), "Regular").expect("the Mac test font is registered")
}

/// The font whose glyphs, with their ids, the Mac test fonts have.
const SOURCE: &str = "Source Sans 3";

/// `text` set in `family`: each glyph's font and glyph id.
fn set_in(db: &FontDb, family: &str, text: &str) -> Vec<(u32, u32)> {
    let layout = layout(db, &point(text, CharStyle { font_family: family.into(), ..style(20.0) }));
    layout.glyphs.iter().map(|g| (g.font_id, g.gid)).collect()
}

#[test]
fn type_in_a_font_with_only_a_mac_roman_table_is_drawn_with_its_glyphs() {
    let db = FontDb::with_font_dirs(vec![]);
    for (tables, text) in [(MacTables::RomanFormat0, "HORSE"), (MacTables::RomanFormat6, "HORSE é ﬁ"), (MacTables::RomanAndUnicode, "HORSE é ﬁ")]
    {
        let face = mac_face(&db, tables);
        let expected: Vec<(u32, u32)> = set_in(&db, SOURCE, text).iter().map(|(_, gid)| (face.id(), *gid)).collect();
        assert_eq!(expected.len(), text.chars().count(), "{text}");
        assert_eq!(set_in(&db, mac_family(tables), text), expected, "{tables:?}");
        // A note on import names the fonts that lack a character of their text.
        assert!(!crate::shape::lacks_a_glyph(&face, text, &style(20.0)), "{tables:?}");
        assert!(crate::shape::lacks_a_glyph(&face, "H\u{416}", &style(20.0)), "{tables:?}: a character outside the table");
    }
}

/// The codes of a Mac Japanese table are not Mac Roman ones: the type goes to the fallback font.
#[test]
fn a_mac_japanese_table_is_not_read_as_mac_roman() {
    let db = FontDb::with_font_dirs(vec![]);
    let face = mac_face(&db, MacTables::Japanese);
    assert_eq!(face.mapped_chars().len(), 0);
    let set = set_in(&db, mac_family(MacTables::Japanese), "HORSE");
    assert_eq!(set.len(), 5);
    assert!(set.iter().all(|(font, _)| *font != face.id()), "{set:?}");
}

/// The Glyphs panel lists the characters of a Mac Roman table by their Unicode code points and
/// leaves their glyphs out of the ones no character maps.
#[test]
fn a_mac_roman_tables_characters_are_listed_as_unicode() {
    let db = FontDb::with_font_dirs(vec![]);
    let face = mac_face(&db, MacTables::RomanFormat6);
    let listed: String = face.mapped_chars().iter().map(|(c, _)| *c).collect();
    assert_eq!(listed, " ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyzéﬁ");
    let source = db.face(SOURCE, "Regular").unwrap();
    let accented = face.glyph_for('é');
    assert_eq!(accented, source.glyph_for('é'));
    assert!(!face.unencoded_glyphs().contains(&accented));
    assert_eq!(face.glyph_origin(accented), source.glyph_origin(accented));
}

/// Browsers read no Mac Roman table, so an embedded copy maps its characters in a Unicode one,
/// both as a subset and whole.
#[test]
fn embedded_copies_of_a_mac_roman_font_have_a_unicode_table() {
    for (fs_type, subset) in [(0, true), (0x0100, false)] {
        let db = FontDb::with_font_dirs(vec![]);
        let font = with_fs_type(mac_font(MacTables::RomanFormat6).unwrap(), fs_type).unwrap();
        assert!(!skrifa::FontRef::new(&font).unwrap().charmap().has_map(), "the font itself has no Unicode table");
        assert_eq!(db.add_font(font), 1);
        let face = db.face(mac_family(MacTables::RomanFormat6), "Regular").unwrap();
        let embedded = face.embed(&['H', 'é']).unwrap();
        assert_eq!(embedded.subset, subset);
        let copy = skrifa::FontRef::new(&embedded.data).unwrap();
        let chars: Vec<char> = copy.charmap().mappings().filter_map(|(c, _)| char::from_u32(c)).collect();
        if subset {
            assert_eq!(chars, ['H', 'é']);
        } else {
            assert_eq!(chars, face.mapped_chars().iter().map(|(c, _)| *c).collect::<Vec<_>>());
            assert_eq!(copy.charmap().map('é').map(|g| g.to_u32()), Some(face.glyph_for('é')));
        }
    }
}

/// Browsers refuse a table that maps a character to a glyph the font does not have, so the Unicode
/// table of a whole copy leaves such a character out.
#[test]
fn a_whole_copy_maps_no_character_to_a_glyph_past_the_last() {
    let mut font = with_fs_type(mac_font(MacTables::RomanFormat6).unwrap(), 0x0100).unwrap();
    let records = skrifa::FontRef::new(&font).unwrap().table_directory.table_records();
    let cmap = records.iter().find(|r| r.tag() == skrifa::Tag::new(b"cmap")).unwrap().offset() as usize;
    // The glyph of `{`, after the table's 12-byte header and the subtable's 10-byte one.
    let glyph = cmap + 12 + 10 + 2 * usize::from(b'{');
    font[glyph..glyph + 2].copy_from_slice(&0xFFFE_u16.to_be_bytes());
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(font), 1);
    let face = db.face(mac_family(MacTables::RomanFormat6), "Regular").unwrap();
    assert_eq!(face.glyph_for('{'), 0xFFFE, "the font's own table has the damaged entry");
    let embedded = face.embed(&['H']).unwrap();
    let charmap = skrifa::FontRef::new(&embedded.data).unwrap().charmap();
    assert_eq!(charmap.map('{'), None);
    assert_eq!(charmap.map('H').map(|g| g.to_u32()), Some(face.glyph_for('H')));
}
