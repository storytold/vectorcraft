//! Embedded fonts: licence flags and subsets a viewer can use.

use skrifa::MetadataProvider;
use skrifa::charmap::MapVariant;
use skrifa::instance::{LocationRef, Size};
use skrifa::raw::types::Tag;
use skrifa::raw::{FontData, FontRead, TableProvider};

use crate::embed::Embedding;
use crate::test_fonts::{
    CONJUNCT_FAMILY, MacTables, THAI_MARK_FAMILY, THAI_VARIABLE_FAMILY, VARIABLE_FAMILY, conjunct_font, mac_family, mac_font, remapped_source_sans,
    source_sans_gid, thai_mark_font, thai_variable_font, variable_font, with_fs_type, with_variation_sequences,
};
use crate::*;

#[test]
fn fs_type_flags_decide_the_embedding() {
    assert_eq!(Embedding::from_fs_type(0), Embedding::Subset, "installable");
    assert_eq!(Embedding::from_fs_type(0x0004), Embedding::Subset, "preview & print");
    assert_eq!(Embedding::from_fs_type(0x0008), Embedding::Subset, "editable");
    assert_eq!(Embedding::from_fs_type(0x0002), Embedding::Forbidden, "restricted");
    assert_eq!(Embedding::from_fs_type(0x0006), Embedding::Subset, "the most permissive bit wins");
    assert_eq!(Embedding::from_fs_type(0x0200), Embedding::Forbidden, "bitmaps only");
    assert_eq!(Embedding::from_fs_type(0x0108), Embedding::Whole, "no subsetting");
}

/// The flags of a font with glyphs of two fonts hold the limits of both, in either order.
#[test]
fn the_stricter_flags_of_two_fonts_keep_the_limits_of_both() {
    for (a, b, want) in [
        (Some(0x0008), Some(0x0004), Some(0x0004)),
        (Some(0), Some(0x0008), Some(0x0008)),
        (Some(0x0004), Some(0x0002), Some(0x0002)),
        // The most permissive usage bit of each counts.
        (Some(0x000c), Some(0x0008), Some(0x0008)),
        // No subsetting and bitmaps only add up with the usage of the other font.
        (Some(0x0108), Some(0x0004), Some(0x0104)),
        (Some(0x0108), Some(0x0204), Some(0x0304)),
        (Some(0x0100), Some(0x0200), Some(0x0300)),
        (Some(0x0100), Some(0x0002), Some(0x0102)),
        // A font without flags reads as preview and print.
        (None, Some(0x0008), Some(0x0004)),
        (None, Some(0x0200), Some(0x0204)),
        (None, None, None),
    ] {
        assert_eq!(embed::stricter_fs_type(a, b), want, "{a:?} and {b:?}");
        assert_eq!(embed::stricter_fs_type(b, a), want, "{b:?} and {a:?}");
    }
}

/// The bundled Source Sans 3 Regular renamed `family` (13 characters, as long as the original
/// name) with OS/2 `fsType` set to `fs_type`.
fn licensed_font(family: &str, fs_type: u16) -> Vec<u8> {
    let mut data = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").to_vec();
    let table = |data: &[u8], tag: &[u8; 4]| {
        let f = skrifa::FontRef::new(data).unwrap();
        let r = f.table_directory.table_records().iter().find(|r| r.tag().to_be_bytes() == *tag).unwrap();
        (r.offset() as usize, r.length() as usize)
    };
    let (os2, _) = table(&data, b"OS/2");
    data[os2 + 8..os2 + 10].copy_from_slice(&fs_type.to_be_bytes());
    let (name, len) = table(&data, b"name");
    assert_eq!(family.len(), "Source Sans 3".len());
    let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
    for (from, to) in [(utf16("Source Sans 3"), utf16(family)), (b"Source Sans 3".to_vec(), family.as_bytes().to_vec())] {
        let mut i = name;
        while let Some(at) = data[i..name + len].windows(from.len()).position(|w| w == from) {
            data[i + at..i + at + to.len()].copy_from_slice(&to);
            i += at + to.len();
        }
    }
    data
}

/// A font file goes with a document (File → Package) only when exports may embed it: not when
/// its license is restricted or allows bitmaps only.
#[test]
fn fonts_exports_may_not_embed_are_not_embeddable() {
    let db = FontDb::with_font_dirs(vec![]);
    for (family, fs_type, embeddable) in [("Bitmap Sans 3", 0x0200, false), ("Lowbit Sans 3", 0x0003, false), ("Wholed Sans 3", 0x0100, true)] {
        assert!(db.add_font(licensed_font(family, fs_type)) > 0, "{family}");
        let face = db.face(family, "Regular").unwrap();
        assert_eq!((face.family.as_str(), face.embeddable()), (family, embeddable), "fsType {fs_type:#06x}");
    }
}

#[test]
fn a_subset_holds_only_the_glyphs_used_and_maps_their_characters() {
    let face = FontDb::global().face("Source Sans 3", "Regular").unwrap();
    assert_eq!(face.embedding(), Embedding::Subset);
    let e = face.embed(&['H', 'e', 'l', 'l', 'o', ' ']).unwrap();
    assert!(e.subset && !e.cff);
    assert!(e.data.len() * 20 < face.data().len(), "{} of {} bytes", e.data.len(), face.data().len());
    let f = skrifa::FontRef::new(&e.data).unwrap();
    // .notdef and the five characters' glyphs.
    assert_eq!(f.maxp().unwrap().num_glyphs(), 6);
    let map = f.charmap();
    let metrics = f.glyph_metrics(Size::unscaled(), LocationRef::default());
    for c in ['H', 'e', 'l', 'o', ' '] {
        let g = map.map(c).unwrap_or_else(|| panic!("{c} mapped"));
        assert_eq!(metrics.advance_width(g).unwrap() as f64, face.advance(face.glyph_for(c)), "{c}: same advance");
    }
    assert!(map.map('x').is_none(), "unused characters are left out");
    let h = f.outline_glyphs().get(map.map('H').unwrap()).unwrap();
    let mut pen = Commands::default();
    h.draw(skrifa::outline::DrawSettings::unhinted(Size::unscaled(), LocationRef::default()), &mut pen).unwrap();
    assert!(pen.0 > 4, "H keeps its outline");
    // The tables a web viewer needs, the licence flags kept and the file checksum right.
    for t in [b"cmap", b"OS/2", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"post", b"glyf", b"loca"] {
        assert!(f.table_data(Tag::new(t)).is_some(), "{}", String::from_utf8_lossy(t));
    }
    let os2 = f.os2().unwrap();
    let source = face.skrifa().unwrap();
    assert_eq!(os2.fs_type(), source.os2().unwrap().fs_type());
    assert_eq!((os2.us_first_char_index(), os2.us_last_char_index()), (' ' as u16, 'o' as u16));
    let (post, source_post) = (f.post().unwrap(), source.post().unwrap());
    assert_eq!((post.version(), post.underline_position()), (source_post.version(), source_post.underline_position()));
    let (words, rest) = e.data.as_chunks::<4>();
    assert!(rest.is_empty());
    assert_eq!(words.iter().fold(0u32, |s, w| s.wrapping_add(u32::from_be_bytes(*w))), 0xb1b0_afba);
}

#[test]
fn cmaps_map_runs_and_characters_beyond_the_basic_plane() {
    let face = FontDb::global().face("Inter", "Regular").unwrap();
    let e = face.embed(&['A', 'B', 'z']).unwrap();
    let f = skrifa::FontRef::new(&e.data).unwrap();
    let cmap = f.cmap().unwrap();
    let (a, b, z) = (cmap.map_codepoint('A').unwrap(), cmap.map_codepoint('B').unwrap(), cmap.map_codepoint('z').unwrap());
    assert!(a != b && b != z && a.to_u32() != 0);
    assert_eq!(cmap.map_codepoint('C'), None);
    // No bundled face maps characters beyond the BMP: the table is checked on its own.
    let raw = embed::cmap(&[(0x41, 1), (0x42, 2), (0x1f600, 3)], None).unwrap();
    let cmap = skrifa::raw::tables::cmap::Cmap::read(FontData::new(&raw)).unwrap();
    assert_eq!(cmap.encoding_records().len(), 2, "format 4 and format 12");
    for (c, g) in [('A', 1), ('B', 2), ('\u{1f600}', 3)] {
        assert_eq!(cmap.map_codepoint(c).map(|g| g.to_u32()), Some(g), "{c}");
    }
    assert_eq!(cmap.map_codepoint('C'), None);
    assert!(embed::cmap(&[], None).is_none());
}

/// A `cmap` of `map` with `sequences`, each a selector, a character and a glyph, for a font with `glyphs` glyphs.
fn cmap_with_sequences(map: &[(u32, u16)], sequences: &[(u32, u32, Option<u16>)], glyphs: u16) -> Vec<u8> {
    let char = |c: u32| char::from_u32(c).unwrap();
    let sequences = sequences.iter().map(|&(selector, c, glyph)| craft_font_cmap::Mapping { base: char(c), selector: char(selector), glyph });
    embed::cmap(map, embed::sequence_subtable(map, sequences.collect(), glyphs)).unwrap()
}

/// The bytes that the OpenType specification gives for a format 14 subtable, in the first encoding record.
#[test]
fn a_cmap_lists_variation_sequences_in_a_format_14_subtable() {
    let raw = cmap_with_sequences(&[(0x41, 1)], &[(0xfe00, 0x41, None), (0xfe01, 0x41, Some(2))], 3);
    let expected = [
        &[0, 14, 0, 0, 0, 49, 0, 0, 0, 2][..],
        // Each selector, and the offsets of its default and its other sequences.
        &[0, 0xfe, 0, 0, 0, 0, 32, 0, 0, 0, 0],
        &[0, 0xfe, 1, 0, 0, 0, 0, 0, 0, 0, 40],
        // One range: A and no character after it. One sequence: A with glyph 2.
        &[0, 0, 0, 1, 0, 0, 0x41, 0],
        &[0, 0, 0, 1, 0, 0, 0x41, 0, 2],
    ]
    .concat();
    // The header and two encoding records.
    assert_eq!(raw[..12], [0, 0, 0, 2, 0, 0, 0, 5, 0, 0, 0, 20]);
    assert_eq!(raw[12..16], [0, 3, 0, 1]);
    assert_eq!(raw[20..69], expected);
}

/// A range holds at most 256 characters, and a gap or a sequence with a glyph of its own ends one.
#[test]
fn a_cmap_lists_every_sequence_of_a_long_run() {
    let map: Vec<(u32, u16)> = (0..600).map(|i| (0x1ff00 + i, 1 + i as u16)).collect();
    let mut sequences: Vec<(u32, u32, Option<u16>)> = vec![];
    for selector in [0xfe00, 0xe0100] {
        sequences.extend(map.iter().filter(|(c, _)| *c != 0x1ff05).map(|&(c, g)| (selector, c, (c == 0x1ff09).then_some(g + 1))));
    }
    let raw = cmap_with_sequences(&map, &sequences, 601);
    let cmap = skrifa::raw::tables::cmap::Cmap::read(FontData::new(&raw)).unwrap();
    let skrifa::raw::tables::cmap::CmapSubtable::Format14(table) = cmap.encoding_records()[0].subtable(cmap.offset_data()).unwrap() else {
        panic!("the first record is not one of variation sequences")
    };
    let mut listed: Vec<(u32, u32, Option<u16>)> = table
        .iter()
        .map(|(c, selector, glyph)| match glyph {
            MapVariant::UseDefault => (selector, c, None),
            MapVariant::Variant(g) => (selector, c, Some(g.to_u32() as u16)),
        })
        .collect();
    listed.sort_unstable();
    assert_eq!(listed, sequences);
}

#[test]
fn the_variation_sequences_of_a_text_are_its_characters_with_a_selector() {
    for (text, expected) in [
        ("", &[][..]),
        ("葛飾", &[]),
        ("\u{e0100}", &[]),
        ("葛\u{e0100}飾葛", &[('葛', '\u{e0100}')]),
        // The shaper reads the first of two selectors with the character.
        ("葛\u{e0100}\u{e0101}", &[('葛', '\u{e0100}')]),
        ("x\u{fe00}x\u{fe01}", &[('x', '\u{fe00}'), ('x', '\u{fe01}')]),
        // The layout features of a font, not its character table, have the Mongolian forms.
        ("\u{1820}\u{180b}", &[]),
    ] {
        assert_eq!(embed::variation_sequences(text).collect::<Vec<_>>(), expected, "{text:?}");
    }
}

/// The selectors of the fonts with variation sequences below.
const FIRST: char = '\u{e0100}';
const SECOND: char = '\u{e0101}';

/// `font`, made from Source Sans 3, with sequences of `I` and `l`: each has one that `n`'s glyph draws and one
/// with the letter's own glyph. Two more can't be drawn: one with a glyph past the font's last, and one
/// with a Mongolian selector.
fn with_sequences(font: &[u8]) -> Vec<u8> {
    let n = source_sans_gid('n');
    let sequences =
        [('I', FIRST, n), ('I', SECOND, None), ('l', FIRST, None), ('l', SECOND, n), ('l', '\u{e0102}', Some(0xfffe)), ('I', '\u{180b}', n)];
    with_variation_sequences(font, &sequences).unwrap()
}

/// A subset has the glyph that the font draws a character with a variation selector with, also in a named
/// instance of a variable font, and no sequences but those asked for.
#[test]
fn a_subset_keeps_the_glyphs_of_variation_sequences() {
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(with_sequences(&variable_font().unwrap())), 3);
    // The characters and sequences asked for, the number of glyphs, and the sequences of the copy, each with
    // the letter whose glyph it has.
    type Row<'a> = (&'a [char], &'a [(char, char)], u16, &'a [(char, char, char)]);
    let rows: [Row<'_>; 6] = [
        (&['I', FIRST], &[('I', FIRST)], 3, &[('I', FIRST, 'n')]),
        (&['I', 'l'], &[('I', SECOND), ('l', FIRST)], 3, &[('l', FIRST, 'l'), ('I', SECOND, 'I')]),
        (&['I', 'l'], &[('I', FIRST), ('l', SECOND), ('I', SECOND)], 4, &[('I', FIRST, 'n'), ('I', SECOND, 'I'), ('l', SECOND, 'n')]),
        (&['I', 'n'], &[('I', FIRST), ('I', FIRST)], 3, &[('I', FIRST, 'n')]),
        // One that the font doesn't have, one of a character that the copy lacks, and the two without a glyph.
        (&['I'], &[('I', '\u{e0102}'), ('l', FIRST), ('l', '\u{e0102}'), ('I', '\u{180b}')], 2, &[]),
        (&['I'], &[], 2, &[]),
    ];
    for style in ["Regular", "Bold"] {
        let face = db.face(VARIABLE_FAMILY, style).unwrap();
        let width = |letter: char| face.advance(u32::from(source_sans_gid(letter).unwrap())).round();
        assert!(width('n') > width('I') && width('n') > width('l'), "{style}: the glyphs can be told apart");
        for (chars, sequences, glyphs, expected) in rows {
            let copy = face.embed_subset(chars, sequences).unwrap();
            assert!(copy.subset);
            let font = skrifa::FontRef::new(&copy.data).unwrap();
            assert_eq!(font.maxp().unwrap().num_glyphs(), glyphs, "{style}: {sequences:?}");
            let (map, metrics) = (font.charmap(), font.glyph_metrics(Size::unscaled(), LocationRef::default()));
            let width_of = |g| f64::from(metrics.advance_width(g).unwrap()).round();
            let listed: Vec<(u32, u32, bool, f64)> = map
                .variant_mappings()
                .map(|(c, selector, glyph)| match glyph {
                    MapVariant::UseDefault => (c, selector, false, width_of(map.map(c).unwrap())),
                    MapVariant::Variant(g) => (c, selector, true, width_of(g)),
                })
                .collect();
            let expected: Vec<(u32, u32, bool, f64)> =
                expected.iter().map(|&(c, selector, letter)| (u32::from(c), u32::from(selector), letter != c, width(letter))).collect();
            assert_eq!(listed, expected, "{style}: {sequences:?}");
            assert_eq!(map.has_variant_map(), !expected.is_empty(), "{style}: {sequences:?}");
            assert_eq!(width_of(map.map('I').unwrap()), width('I'), "{style}: the letter alone keeps its glyph");
        }
    }
}

/// A copy with all glyphs whose character table is written anew, of a named instance or of a font with only
/// a Mac Roman table, lists the sequences that the font can draw.
#[test]
fn a_whole_copy_keeps_the_variation_sequences_of_its_font() {
    let n = MapVariant::Variant(skrifa::GlyphId::new(u32::from(source_sans_gid('n').unwrap())));
    let expected = [('l', FIRST, MapVariant::UseDefault), ('I', FIRST, n), ('I', SECOND, MapVariant::UseDefault), ('l', SECOND, n)]
        .map(|(c, selector, glyph)| (u32::from(c), u32::from(selector), glyph));
    let mac = MacTables::RomanFormat6;
    for (font, family, style) in [(variable_font().unwrap(), VARIABLE_FAMILY, "Bold"), (mac_font(mac).unwrap(), mac_family(mac), "Regular")] {
        let db = FontDb::with_font_dirs(vec![]);
        // A table of sequences before the one that is read.
        let font = with_variation_sequences(&font, &[('I', FIRST, None), ('l', '\u{e0103}', None)]).unwrap();
        assert!(db.add_font(with_fs_type(with_sequences(&font), 0x0100).unwrap()) > 0, "{family}");
        let copy = db.face(family, style).unwrap().embed(&['I']).unwrap();
        assert!(!copy.subset, "{family}");
        let map = skrifa::FontRef::new(&copy.data).unwrap().charmap();
        assert_eq!(map.variant_mappings().collect::<Vec<_>>(), expected, "{family}");
        assert_eq!(map.map('I').map(|g| g.to_u32()), source_sans_gid('I').map(u32::from), "{family}");
    }
}

/// A font can list a sequence with a glyph of its own for a character that it has no glyph for alone. A subset
/// with only that sequence has the glyph.
#[test]
fn a_subset_keeps_a_sequence_whose_character_has_no_glyph_alone() {
    let db = FontDb::with_font_dirs(vec![]);
    let font = with_variation_sequences(&variable_font().unwrap(), &[('葛', FIRST, source_sans_gid('n'))]).unwrap();
    assert!(db.add_font(font) > 0);
    for style in ["Regular", "Bold"] {
        let face = db.face(VARIABLE_FAMILY, style).unwrap();
        assert_eq!(face.glyph_for('葛'), 0, "{style}");
        assert_eq!(face.glyph_for_sequence('葛', FIRST), source_sans_gid('n').map(u32::from), "{style}");
        let copy = face.embed_subset(&['葛', FIRST], &[('葛', FIRST)]).unwrap();
        assert!(copy.subset, "{style}");
        let font = skrifa::FontRef::new(&copy.data).unwrap();
        assert_eq!(font.maxp().unwrap().num_glyphs(), 2, "{style}");
        assert_eq!(font.charmap().map('葛'), None, "{style}");
        assert_eq!(font.charmap().map_variant('葛', FIRST), Some(MapVariant::Variant(skrifa::GlyphId::new(1))), "{style}");
    }
}

/// Sequences can share a glyph, so a font can list more of them than it has glyphs. A whole copy has them all.
#[test]
fn a_whole_copy_keeps_more_sequences_than_the_font_has_glyphs() {
    let font = variable_font().unwrap();
    let glyphs = skrifa::FontRef::new(&font).unwrap().maxp().unwrap().num_glyphs();
    let n = source_sans_gid('n');
    let bases: Vec<char> = (0..=u32::from(glyphs)).map(|i| char::from_u32(0x4e00 + i).unwrap()).collect();
    let sequences: Vec<_> = bases.iter().map(|&c| (c, FIRST, n)).collect();
    let db = FontDb::with_font_dirs(vec![]);
    assert!(db.add_font(with_fs_type(with_variation_sequences(&font, &sequences).unwrap(), 0x0100).unwrap()) > 0);
    let copy = db.face(VARIABLE_FAMILY, "Bold").unwrap().embed(&['I']).unwrap();
    assert!(!copy.subset);
    let map = skrifa::FontRef::new(&copy.data).unwrap().charmap();
    let n = MapVariant::Variant(skrifa::GlyphId::new(u32::from(n.unwrap())));
    let missing = bases.iter().filter(|c| map.map_variant(**c, FIRST) != Some(n)).count();
    assert_eq!(missing, 0, "of {}", bases.len());
}

/// `font` with the tables `changes` ([`crate::test_fonts::with_tables`]).
fn with_tables(font: &[u8], changes: &[(&[u8; 4], Option<Vec<u8>>)]) -> Vec<u8> {
    crate::test_fonts::with_tables(font, changes).unwrap()
}

/// The table `tag` of `font`.
fn table_of(font: &[u8], tag: &[u8; 4]) -> Vec<u8> {
    skrifa::FontRef::new(font).unwrap().table_data(Tag::new(tag)).unwrap().as_bytes().to_vec()
}

/// Browsers refuse a font without an `OS/2` or `post` table, or with an `OS/2` table shorter than a
/// version 0 one, so an embedded copy gets the whole tables.
#[test]
fn embedded_copies_have_the_tables_browsers_require() {
    let licensed = licensed_font("Os2les Sans 3", 0);
    for post in [None, Some(vec![0, 3])] {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(with_tables(&licensed, &[(b"OS/2", None), (b"post", post)])), 1);
        let face = db.face("Os2les Sans 3", "Regular").unwrap();
        let embedded = face.embed(&['H', 'e']).unwrap();
        assert!(embedded.subset);
        let copy = skrifa::FontRef::new(&embedded.data).unwrap();
        let (os2, hhea, head) = (copy.os2().unwrap(), copy.hhea().unwrap(), copy.head().unwrap());
        assert_eq!((os2.version(), os2.fs_type(), os2.us_weight_class(), os2.us_width_class()), (0, 0, 400, 5));
        let typo = (os2.s_typo_ascender(), os2.s_typo_descender(), os2.s_typo_line_gap());
        assert_eq!(typo, (hhea.ascender().to_i16(), hhea.descender().to_i16(), hhea.line_gap().to_i16()));
        assert!(i32::from(os2.us_win_ascent()) >= i32::from(head.y_max()) && i32::from(os2.us_win_descent()) >= -i32::from(head.y_min()));
        let chars: Vec<u32> = copy.charmap().mappings().map(|(c, _)| c).collect();
        let ends = (u32::from(os2.us_first_char_index()), u32::from(os2.us_last_char_index()));
        assert_eq!(Some(ends), chars.iter().copied().min().zip(chars.iter().copied().max()));
        assert_eq!(copy.post().unwrap().version(), skrifa::raw::types::Version16Dot16::VERSION_3_0);
    }
}

#[test]
fn a_named_instance_with_a_short_post_table_can_be_embedded() {
    let font = with_tables(&variable_font().unwrap(), &[(b"post", Some(vec![0, 3]))]);
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(font), 3);
    let bold = db.face(VARIABLE_FAMILY, "Bold").unwrap();
    assert!(!bold.variations().is_empty());
    let embedded = bold.embed(&['l']).unwrap();
    assert!(embedded.subset);
    assert!(skrifa::FontRef::new(&embedded.data).unwrap().post().is_ok());
}

/// The `OS/2` table written for a named instance has the weight, style and average width of that
/// instance, and not those of the font's default one, also when the font has a table that is too short.
#[test]
fn a_named_instance_without_an_os2_table_is_embedded_with_its_own_weight() {
    let font = with_tables(&variable_font().unwrap(), &[(b"OS/2", None)]);
    let source = skrifa::FontRef::new(&font).unwrap();
    // Only the glyphs up to the last one that the axis widens count in the average.
    let widened = crate::test_fonts::VARIABLE_CHARS.chars().map(|c| source.charmap().map(c).unwrap().to_u32());
    let count = u16::try_from(widened.max().unwrap() + 1).unwrap();
    let mut maxp = table_of(&font, b"maxp");
    maxp[4..6].copy_from_slice(&count.to_be_bytes());
    let few = with_tables(&font, &[(b"maxp", Some(maxp))]);
    let few = skrifa::FontRef::new(&few).unwrap();
    let average = |table: &[u8]| skrifa::raw::tables::os2::Os2::read(FontData::new(table)).unwrap().x_avg_char_width();
    let regular = average(&embed::os2_table(&few).unwrap());

    let whole = variable_font().unwrap();
    let own = table_of(&whole, b"OS/2");
    let cut = |len: usize| with_tables(&whole, &[(b"OS/2", Some(own[..len].to_vec()))]);
    // Without a table, and with one that ends before its style flags and one that ends after them.
    for (what, font) in [("no table", font.clone()), ("32 bytes", cut(32)), ("68 bytes", cut(68))] {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(font), 3, "{what}");
        for (style, weight, selection) in [("SemiBold", 550, 0x40), ("Bold", 700, 0x20)] {
            let face = db.face(VARIABLE_FAMILY, style).unwrap();
            let embedded = face.embed(&['l']).unwrap();
            let os2 = skrifa::FontRef::new(&embedded.data).unwrap().os2().unwrap();
            assert_eq!((os2.us_weight_class(), os2.fs_selection().bits()), (weight, selection), "{what}, {style}");
            assert!(average(&embed::instance_os2_table(&few, Some(&face)).unwrap()) > regular, "{what}, {style} is wider");
        }
    }
}

/// A subset is taken from the font's own file when the subsetter reads its `post` table. A table
/// with a cut header or name index list is replaced by one of version 3 that keeps its header fields.
#[test]
fn a_damaged_post_table_is_replaced_before_subsetting() {
    let licensed = licensed_font("Postcut Sans3", 0);
    // Version 2, an italic angle of -12 degrees and an underline at -100 units, 50 thick.
    let mut header = vec![0; 32];
    header[..12].copy_from_slice(&[0, 2, 0, 0, 0xFF, 0xF4, 0, 0, 0xFF, 0x9C, 0, 50]);
    let nameless = [&[0, 3, 0, 0], &header[4..]].concat();
    let list = |count: u16, indices: usize| [&header[..], &count.to_be_bytes(), &vec![0; 2 * indices]].concat();
    let glyphs = skrifa::FontRef::new(&licensed).unwrap().maxp().unwrap().num_glyphs();
    let whole = usize::from(glyphs);
    for (what, post, damaged) in [
        ("a whole list", list(glyphs, whole), false),
        ("no names", nameless.clone(), false),
        ("a cut header", header[..12].to_vec(), true),
        ("no list", header.clone(), true),
        ("a list that ends early", list(glyphs, whole - 1), true),
        ("a list for fewer glyphs", list(glyphs - 1, whole - 1), true),
    ] {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(with_tables(&licensed, &[(b"post", Some(post.clone()))])), 1, "{what}");
        let face = db.face("Postcut Sans3", "Regular").unwrap();
        let (source, index) = face.subset_source().unwrap();
        assert_eq!((source.as_ref() == face.file_data(), index), (!damaged, 0), "{what}");
        assert_eq!(table_of(&source, b"post"), if damaged { nameless.clone() } else { post }, "{what}");
        assert!(face.embed(&['H']).unwrap().subset, "{what}");
    }
}

/// The copy of a font collection's face with a damaged `post` table is of that face alone.
#[test]
fn a_damaged_post_table_in_a_collection_is_replaced_in_its_own_face() {
    let second = with_tables(&licensed_font("Posttwo Sans3", 0), &[(b"post", Some(vec![0, 3]))]);
    let db = FontDb::with_font_dirs(vec![]);
    let faces = [licensed_font("Postone Sans3", 0), second.clone(), licensed_font("Postthr Sans3", 0)];
    assert_eq!(db.add_font(super::sysfonts::collection(&faces)), 3);
    let face = db.face("Posttwo Sans3", "Regular").unwrap();
    assert_eq!(face.face_index(), 1);
    let (source, index) = face.subset_source().unwrap();
    assert_eq!(index, 0);
    assert_eq!(table_of(&source, b"name"), table_of(&second, b"name"));
    assert_eq!(table_of(&source, b"post").len(), 32);
    // A face whose table is whole is read from the collection.
    let third = db.face("Postthr Sans3", "Regular").unwrap();
    let (source, index) = third.subset_source().unwrap();
    assert_eq!((source.as_ref() == third.file_data(), index), (true, 2));
}

/// A header field of a `post` table that is cut in the middle is not kept, and those before it are.
#[test]
fn a_cut_post_header_keeps_its_complete_fields() {
    let bytes = [0, 3, 0, 0, 0xFF, 0xF4, 0x80, 0, 0xFF, 0x9C, 0, 50];
    for (len, angle, underline) in [(6, 0.0, -75), (9, -11.5, -75), (11, -11.5, -100)] {
        let font = with_tables(&licensed_font("Posthdr Sans3", 0), &[(b"post", Some(bytes[..len].to_vec()))]);
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(font), 1);
        let (source, _) = db.face("Posthdr Sans3", "Regular").unwrap().subset_source().map(|(s, i)| (s.into_owned(), i)).unwrap();
        let post = skrifa::FontRef::new(&source).unwrap().post().unwrap();
        let got = (post.italic_angle().to_f64(), post.underline_position().to_i16(), post.underline_thickness().to_i16());
        assert_eq!(got, (angle, underline, 50), "{len} bytes");
    }
}

/// The 68-byte `OS/2` table of old Mac fonts keeps its fields and gets the ones it lacks.
#[test]
fn a_short_os2_table_keeps_its_fields_in_an_embedded_copy() {
    let licensed = licensed_font("Os2cut Sans 3", 0x0004);
    let mut short = table_of(&licensed, b"OS/2");
    short.truncate(68);
    short[4..6].copy_from_slice(&600_u16.to_be_bytes());
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(with_tables(&licensed, &[(b"OS/2", Some(short.clone()))])), 1);
    let face = db.face("Os2cut Sans 3", "Regular").unwrap();
    let embedded = face.embed(&['H', 'e']).unwrap();
    let written = table_of(&embedded.data, b"OS/2");
    // All but the version and the first and last character.
    assert_eq!(written[2..64], short[2..64]);
    let copy = skrifa::FontRef::new(&embedded.data).unwrap();
    let os2 = copy.os2().unwrap();
    assert_eq!((os2.version(), os2.fs_type(), os2.us_weight_class()), (0, 4, 600));
    assert_eq!((os2.us_first_char_index(), os2.us_last_char_index()), ('H' as u16, 'e' as u16));
    assert_eq!(os2.s_typo_ascender(), copy.hhea().unwrap().ascender().to_i16());
}

/// The license flags of a 68-byte `OS/2` table count as those of a longer one do, and a table that
/// ends before them states no restriction.
#[test]
fn a_short_os2_table_decides_the_embedding() {
    let whole = licensed_font("Os2lic Sans 3", 0);
    for (fs_type, len, want) in [(0x0002_u16, 68, Embedding::Forbidden), (0x0100, 68, Embedding::Whole), (0x0002, 8, Embedding::Subset)] {
        let mut os2 = table_of(&whole, b"OS/2");
        os2[8..10].copy_from_slice(&fs_type.to_be_bytes());
        os2.truncate(len);
        let db = FontDb::with_font_dirs(vec![]);
        let mut changes = vec![(b"OS/2", Some(os2))];
        if want == Embedding::Whole {
            changes.push((b"post", None));
        }
        assert_eq!(db.add_font(with_tables(&whole, &changes)), 1);
        let face = db.face("Os2lic Sans 3", "Regular").unwrap();
        assert_eq!(face.embedding(), want, "fsType {fs_type:#06x} in {len} bytes");
        let copy = face.embed(&['H']);
        assert_eq!(copy.as_ref().map(|c| c.subset), (want != Embedding::Forbidden).then_some(want == Embedding::Subset));
        // The copy holds a whole table.
        assert!(copy.as_ref().is_none_or(|c| table_of(&c.data, b"OS/2").len() >= 78), "{len} bytes");
        if want == Embedding::Whole {
            let copy = copy.unwrap();
            assert!(skrifa::FontRef::new(&copy.data).unwrap().post().is_ok());
        }
    }
}

/// A written `OS/2` table takes bold and italic from the `head` table; a font without a `head` table
/// gets none, and a table that is long enough is used as it is.
#[test]
fn a_written_os2_table_has_the_style_of_the_head_table() {
    let bold = include_bytes!("../../../../assets/fonts/SourceSans3-Bold.ttf").as_slice();
    let italic = include_bytes!("../../../../assets/fonts/SourceSans3-It.ttf").as_slice();
    for (font, weight, selection) in [(bold, 700, 0x20), (italic, 400, 0x01)] {
        let bare = with_tables(font, &[(b"OS/2", None)]);
        let table = embed::os2_table(&skrifa::FontRef::new(&bare).unwrap()).unwrap();
        let os2 = skrifa::raw::tables::os2::Os2::read(FontData::new(&table)).unwrap();
        assert_eq!((os2.us_weight_class(), os2.fs_selection().bits()), (weight, selection));
        assert!(os2.x_avg_char_width() > 0 && os2.y_strikeout_size() > 0);
    }
    let headless = with_tables(bold, &[(b"OS/2", None), (b"head", None)]);
    assert!(embed::os2_table(&skrifa::FontRef::new(&headless).unwrap()).is_none());
    assert_eq!(embed::os2_table(&skrifa::FontRef::new(bold).unwrap()).unwrap().as_ref(), table_of(bold, b"OS/2"));
}

/// Counts outline commands.
#[derive(Default)]
struct Commands(usize);

impl skrifa::outline::OutlinePen for Commands {
    fn move_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }
    fn line_to(&mut self, _: f32, _: f32) {
        self.0 += 1;
    }
    fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
        self.0 += 1;
    }
    fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
        self.0 += 1;
    }
    fn close(&mut self) {}
}

/// Whether the font `data` has a `GPOS` table.
fn has_gpos(data: &[u8]) -> bool {
    skrifa::FontRef::new(data).unwrap().table_data(Tag::new(b"GPOS")).is_some()
}

/// Thai marks are placed by the face's GSUB and GPOS features, which subsets leave out: a face
/// asked for a Thai mark it has goes whole, unless the file may not hold the whole face.
#[test]
fn a_face_embedded_for_thai_goes_whole_with_its_layout_features() {
    let db = FontDb::with_font_dirs(vec![]);
    let font = thai_mark_font().unwrap();
    assert_eq!(db.add_font(font.clone()), 1);
    let face = db.face(THAI_MARK_FAMILY, "Regular").unwrap();
    assert_eq!(face.embedding(), Embedding::Subset);
    assert!(has_gpos(face.data()), "the fixture has mark positioning");
    let e = face.embed(&['ก', '\u{0e49}']).unwrap();
    assert!(!e.subset, "Thai is embedded whole");
    assert!(has_gpos(&e.data), "mark positioning kept");
    let refused = face.embed_subset(&['ก', '\u{0e49}'], &[]).unwrap();
    assert!(refused.subset && !has_gpos(&refused.data), "a subset where the whole face may not be embedded");
    // Latin letters, a consonant alone, the baht sign, and a mark the font doesn't have.
    for chars in [&['H'][..], &['ก', '฿'], &['H', '\u{0e48}']] {
        let e = face.embed(chars).unwrap();
        assert!(e.subset && !has_gpos(&e.data), "{chars:?}");
    }
    // A font without layout features has none to keep.
    let bare = FontDb::with_font_dirs(vec![]);
    assert_eq!(bare.add_font(with_tables(&font, &[(b"GPOS", None)])), 1);
    assert!(bare.face(THAI_MARK_FAMILY, "Regular").unwrap().embed(&['ก', '\u{0e49}']).unwrap().subset);
    // The layout tables of Apple systems count as the others do.
    for (tag, table) in [(b"morx", vec![0, 2, 0, 0, 0, 0, 0, 0]), (b"mort", vec![0, 1, 0, 0, 0, 0, 0, 0])] {
        let name = String::from_utf8_lossy(tag);
        let apple = FontDb::with_font_dirs(vec![]);
        assert_eq!(apple.add_font(with_tables(&font, &[(b"GPOS", None), (tag, Some(table.clone()))])), 1, "{name}");
        let e = apple.face(THAI_MARK_FAMILY, "Regular").unwrap().embed(&['ก', '\u{0e49}']).unwrap();
        assert!(!e.subset, "{name}");
        assert_eq!(table_of(&e.data, tag), table, "{name}");
    }
}

/// Marks placed by layout features, letters that decompose into parts with marks, and joining
/// letters count. Shared marks count when their script extensions include Devanagari.
#[test]
fn characters_set_by_layout_features_are_told_from_those_drawn_as_they_are() {
    // Thai mai tho and sara am, Lao mai tho, sara am and the sign below, the Khmer coeng, the Myanmar
    // asat and medial ya, a Tibetan subjoined letter, the virama of each Indic script from Devanagari to
    // Sinhala, the Devanagari vowel sign I, Devanagari stress sign udatta (U+0951), and Vedic tone
    // karshana (U+1CD0).
    // Devanagari, Bengali, Gurmukhi, Tibetan, and Tamil letters with canonical decompositions
    // that contain marks also count, as do Mongolian and Phags-pa letters.
    let set = "\u{e49}\u{e33}\u{ec9}\u{eb3}\u{ebc}\u{17d2}\u{103a}\u{103b}\u{f90}\
               \u{94d}\u{9cd}\u{a4d}\u{acd}\u{b4d}\u{bcd}\u{c4d}\u{ccd}\u{d4d}\u{dca}\u{93f}\u{951}\u{1cd0}\
               \u{958}\u{9dc}\u{a33}\u{f43}\u{b94}\u{1820}\u{a840}";
    // The same in other scripts written from left to right: the Javanese pangkon, the Balinese adeg adeg and
    // akara tedung (a letter in two parts), the Sundanese pamaaeh, the Tai Tham sakot, vowel signs of Cham,
    // Limbu, Buginese and Tagalog, the Meetei Mayek apun iyek, the Lepcha nukta, the viramas of Brahmi,
    // Chakma and Grantha, a Kaithi letter with a nukta, the Ethiopic gemination mark, the Cyrillic titlo, and
    // an Egyptian hieroglyph joiner.
    let set_elsewhere = "\u{a9c0}\u{1b44}\u{1b06}\u{1baa}\u{1a60}\u{aa29}\u{1920}\u{1a17}\u{1712}\u{abed}\u{1c37}\
                         \u{11046}\u{11133}\u{1134d}\u{1109a}\u{135d}\u{483}\u{13430}";
    // Letters of Thai, Lao, Khmer, Myanmar, Tibetan and Devanagari, the baht sign, a Devanagari digit and
    // danda, a Latin letter, a combining acute accent, a combining tilde whose extensions include
    // Thai, a kana voiced mark, a Hebrew point, and an Arabic vowel mark.
    let as_drawn = "\u{e01}\u{e81}\u{1780}\u{1000}\u{f40}\u{915}\u{e3f}\u{967}\u{964}a\u{301}\u{303}\u{3099}\u{5b0}\u{64e}";
    // Letters of Javanese and Balinese, letters composed with a mark that scripts share (Latin, Cyrillic and
    // kana), a Hangul syllable, a Hebrew letter composed with a point, and marks of Syriac, Thaana, N'Ko and
    // Adlam.
    let drawn_elsewhere = "\u{a984}\u{1b05}\u{e9}\u{439}\u{304c}\u{ac00}\u{fb2a}\u{730}\u{7a6}\u{7eb}\u{1e944}";
    for (chars, expected) in [(set, true), (set_elsewhere, true), (as_drawn, false), (drawn_elsewhere, false)] {
        let wrong: Vec<char> = chars.chars().filter(|c| crate::embed::is_set_by_layout(*c) != expected).collect();
        assert!(wrong.is_empty(), "{expected}: {}", wrong.iter().map(|c| c.escape_unicode().to_string()).collect::<String>());
    }
}

/// An accent needs the layout features on a letter that it doesn't compose with in the font, and so do
/// the jamo of a syllable that the font has no glyph for. A font without layout features has none to
/// place them by.
#[test]
fn a_cluster_with_a_part_beside_its_letter_needs_the_layout_features() {
    const FAMILY: &str = "Accent Sans 3";
    const JAMO_FAMILY: &str = "Jamotest Sans";
    let accents = licensed_font(FAMILY, 0);
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(accents.clone()), 1);
    let face = db.face(FAMILY, "Regular").unwrap();
    for cluster in ["x\u{301}", "m\u{303}", "e\u{323}\u{301}", "e\u{301}\u{304}"] {
        assert!(face.needs_layout_for_cluster(cluster), "{cluster:?}");
    }
    // Letters alone and composed, a ligature, characters that show nothing, and a mark the font lacks.
    for cluster in ["x", "é", "e\u{301}", "e\u{302}\u{323}", "fi", "x\u{200D}", "x\u{FE0F}", "x\u{34F}", "x\u{489}"] {
        assert!(!face.needs_layout_for_cluster(cluster), "{cluster:?}");
    }
    let bare = FontDb::with_font_dirs(vec![]);
    assert_eq!(bare.add_font(with_tables(&accents, &[(b"GPOS", None), (b"GSUB", None)])), 1);
    assert!(!bare.face(FAMILY, "Regular").unwrap().needs_layout_for_cluster("x\u{301}"));

    // The jamo of 하 and an old vowel, and 하 itself.
    let jamo = [('\u{1112}', 'a'), ('\u{1161}', 'b'), ('\u{119E}', 'c'), ('\u{D558}', 'd')];
    assert_eq!(db.add_font(remapped_source_sans(JAMO_FAMILY, "JamotestSans-Regular", &jamo).unwrap()), 1);
    let face = db.face(JAMO_FAMILY, "Regular").unwrap();
    assert!(face.needs_layout_for_cluster("\u{1112}\u{119E}"));
    assert!(!face.needs_layout_for_cluster("\u{1112}\u{1161}"));
}

/// A font embedded whole draws an accent on a letter that it doesn't compose with where its source does,
/// and a subset draws it elsewhere.
#[test]
fn a_whole_embedded_font_places_an_accent_as_the_source() {
    use vectorcraft_doc::CharStyle;

    const TEXT: &str = "x\u{301}";
    let loaded = |font: Vec<u8>| {
        let db = FontDb::with_font_dirs(vec![]);
        assert_eq!(db.add_font(font), 1);
        db
    };
    // From the letter to the accent in the font added last, at 1000 points.
    let accent = |db: &FontDb| {
        let face = db.loaded_faces().pop().expect("the newly loaded face");
        let style = CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size: 1000.0, ..CharStyle::default() };
        let glyphs = layout(db, &TextObject::point(Point::ZERO, TEXT, style)).glyphs;
        let [letter, accent] = glyphs.as_slice() else { panic!("{} glyphs", glyphs.len()) };
        assert!(letter.font_id == face.id() && accent.font_id == face.id(), "each glyph comes from the face under test");
        accent.xf.translation() - letter.xf.translation()
    };
    let source = loaded(licensed_font("Accent Sans 3", 0));
    let face = source.face("Accent Sans 3", "Regular").unwrap();
    let chars: Vec<char> = TEXT.chars().collect();
    let whole = face.embed_with_layout(&chars, &[]).unwrap();
    assert!(!whole.subset);
    assert!((accent(&loaded(whole.data)) - accent(&source)).hypot() < 1e-6);
    let subset = face.embed(&chars).unwrap();
    assert!(subset.subset, "the characters alone don't say that one stands on the other");
    assert!((accent(&loaded(subset.data)) - accent(&source)).hypot() > 10.0);
}

/// The embedded font draws a Devanagari conjunct with the glyphs of its source. A subset draws each of
/// the characters with a glyph of its own.
#[test]
fn a_whole_embedded_font_forms_the_same_conjunct_as_the_source() {
    use vectorcraft_doc::{CharStyle, Composer};

    const TEXT: &str = "क\u{94d}क\u{93f}";
    let chars: Vec<_> = TEXT.chars().collect();
    let draw = |db: &FontDb, face: &FontFace| {
        let style = CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size: 20.0, ..CharStyle::default() };
        let mut text = TextObject::point(Point::ZERO, TEXT, style);
        text.para.composer = Composer::EveryLine;
        layout(db, &text)
            .glyphs
            .iter()
            .map(|glyph| {
                assert_eq!(glyph.font_id, face.id(), "each glyph comes from the face under test");
                glyph.gid
            })
            .collect::<Vec<_>>()
    };

    let source_db = FontDb::with_font_dirs(vec![]);
    assert_eq!(source_db.add_font(conjunct_font().unwrap()), 1);
    let source = source_db.face(CONJUNCT_FAMILY, "Regular").unwrap();
    let source_ids = draw(&source_db, &source);
    assert_eq!(source_ids, ['i', 'k', 'K'].map(|c| u32::from(source_sans_gid(c).unwrap())));

    let whole = source.embed(&chars).unwrap();
    assert!(!whole.subset);
    let whole_db = FontDb::with_font_dirs(vec![]);
    assert_eq!(whole_db.add_font(whole.data), 1);
    let whole_face = whole_db.face(CONJUNCT_FAMILY, "Regular").unwrap();
    assert_eq!(draw(&whole_db, &whole_face), source_ids);

    let subset = source.embed_subset(&chars, &[]).unwrap();
    assert!(subset.subset);
    let subset_db = FontDb::with_font_dirs(vec![]);
    assert_eq!(subset_db.add_font(subset.data), 1);
    let subset_face = subset_db.loaded_faces().pop().expect("the newly loaded subset face");
    let mut subset_ids = draw(&subset_db, &subset_face);
    let font = subset_face.skrifa().unwrap();
    let map = font.charmap();
    // The subset has separate glyphs for both consonants, the halant, and the vowel sign.
    let mut nominal_ids: Vec<_> = chars.iter().map(|&c| map.map(c).unwrap().to_u32()).collect();
    nominal_ids.sort_unstable();
    subset_ids.sort_unstable();
    assert_eq!(subset_ids, nominal_ids);
}

/// A named instance that sets Thai marks is embedded as a static font that keeps the layout tables and
/// the glyph ids they name, without the data for axes that the static font doesn't have.
#[test]
fn a_named_instance_embedded_for_thai_keeps_its_layout_features() {
    let mort = vec![0, 1, 0, 0, 0, 0, 0, 0];
    let font = with_tables(&thai_variable_font(true).unwrap(), &[(b"mort", Some(mort.clone()))]);
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(font.clone()), 3);
    let bold = db.face(THAI_VARIABLE_FAMILY, "Bold").unwrap();
    let e = bold.embed(&['ก', '\u{0e49}']).unwrap();
    assert!(!e.subset);
    let copy = skrifa::FontRef::new(&e.data).unwrap();
    assert!(copy.fvar().is_err(), "a static font");
    assert_eq!(table_of(&e.data, b"GPOS"), table_of(&font, b"GPOS"));
    assert_eq!(table_of(&e.data, b"mort"), mort);
    let source = skrifa::FontRef::new(&font).unwrap();
    for c in ['ก', '\u{0e49}', 'l'] {
        let gid = copy.charmap().map(c);
        assert!(gid.is_some() && gid == source.charmap().map(c), "{c}: {gid:?}");
    }
    let mut gdef = table_of(&font, b"GDEF");
    gdef[14..18].fill(0);
    assert_eq!(table_of(&e.data, b"GDEF"), gdef);
    assert!(bold.embed(&['l']).unwrap().subset, "still a subset without Thai marks");
    // The default instance places its marks as the tables say, and so does a font whose layout
    // tables don't change along its axes.
    assert!(bold.marks_vary() && !db.face(THAI_VARIABLE_FAMILY, "Regular").unwrap().marks_vary());
    let fixed = FontDb::with_font_dirs(vec![]);
    assert_eq!(fixed.add_font(thai_variable_font(false).unwrap()), 3);
    assert!(!fixed.face(THAI_VARIABLE_FAMILY, "Bold").unwrap().marks_vary());
}

/// A named instance of a font with a glyph that can't be read isn't embedded whole. Characters drawn with
/// other glyphs still give a subset.
#[test]
fn an_unreadable_glyph_keeps_a_named_instance_from_embedding_whole() {
    let font = thai_variable_font(true).unwrap();
    let mut loca = table_of(&font, b"loca");
    // The last glyph, which draws none of the characters below, ends after one byte, inside its contour count.
    let end = loca.len();
    let last = u32::from_be_bytes(loca[end - 8..end - 4].try_into().unwrap());
    loca[end - 4..].copy_from_slice(&(last + 1).to_be_bytes());
    let damaged = with_tables(&font, &[(b"loca", Some(loca))]);
    let source = FontDb::with_font_dirs(vec![]);
    let broken = FontDb::with_font_dirs(vec![]);
    assert_eq!(source.add_font(font), 3);
    assert_eq!(broken.add_font(damaged), 3);
    for style in ["SemiBold", "Bold"] {
        assert!(source.face(THAI_VARIABLE_FAMILY, style).unwrap().can_embed_with_layout(), "{style}");
        let face = broken.face(THAI_VARIABLE_FAMILY, style).unwrap();
        assert!(!face.can_embed_with_layout(), "{style}");
        let chars = ['ก', '\u{0e49}'];
        let subset = face.embed_with_layout(&chars, &[]).unwrap();
        assert!(subset.subset, "{style}");
        let copy = skrifa::FontRef::new(&subset.data).unwrap();
        assert!(chars.into_iter().all(|c| copy.charmap().map(c).is_some()), "{style}");
    }
}

/// The offset to a layout table's variation data is cleared where the table's version has one.
#[test]
fn static_layout_tables_have_no_variation_data() {
    let table = |minor: u8| {
        let mut t = vec![7; 20];
        t[..4].copy_from_slice(&[0, 1, 0, minor]);
        t
    };
    for (tag, minor, cleared) in [
        (b"GPOS", 0, None),
        (b"GPOS", 1, Some(10..14)),
        (b"GSUB", 0, None),
        (b"GSUB", 1, Some(10..14)),
        (b"GDEF", 2, None),
        (b"GDEF", 3, Some(14..18)),
        (b"morx", 3, None),
    ] {
        let mut want = table(minor);
        if let Some(at) = cleared {
            want[at].fill(0);
        }
        assert_eq!(embed::static_layout_table(Tag::new(tag), &table(minor)), want, "{} 1.{minor}", String::from_utf8_lossy(tag));
    }
    // One cut before its header ends stays as it is.
    assert_eq!(embed::static_layout_table(Tag::new(b"GPOS"), &[0, 1, 0, 1]), [0, 1, 0, 1]);
}
