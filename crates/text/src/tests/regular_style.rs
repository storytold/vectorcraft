//! A family's regular face when no style or Regular is asked for: its upright face of normal width
//! nearest weight 400, whatever it calls that face (DejaVu Sans calls it Book) and whichever of the
//! family's faces loaded first (#13174).

use write_fonts::FontBuilder;
use write_fonts::types::Tag;

use crate::test_fonts::name_table;
use crate::*;

pub(crate) const FAMILY: &str = "Widthtest Sans";

/// The bundled Source Sans 3 Regular with the name records `records` (name ID, text) and the OS/2
/// weight class `weight` and width class `width` (5 is normal, 4 semi-condensed).
pub(crate) fn face(records: &[(u16, &str)], weight: u16, width: u16) -> Vec<u8> {
    face_slanted(records, weight, width, false)
}

/// [`face`], marked italic by its OS/2 selection flags when `italic`.
fn face_slanted(records: &[(u16, &str)], weight: u16, width: u16, italic: bool) -> Vec<u8> {
    const BASE: &[u8] = include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf");
    let font = skrifa::FontRef::new(BASE).expect("the bundled font parses");
    let mut builder = FontBuilder::new();
    builder.add_raw(Tag::new(b"name"), name_table(records).expect("a name table"));
    for r in font.table_directory.table_records() {
        let tag = Tag::new(&r.tag().to_be_bytes());
        if builder.contains(tag) {
            continue;
        }
        let mut data = font.table_data(r.tag()).expect("the table's data").as_bytes().to_vec();
        if tag == Tag::new(b"OS/2") {
            // usWeightClass at byte 4, usWidthClass at byte 6.
            data[4..6].copy_from_slice(&weight.to_be_bytes());
            data[6..8].copy_from_slice(&width.to_be_bytes());
            if italic {
                // fsSelection at byte 62: ITALIC (bit 0) set, REGULAR (bit 6) cleared.
                let flags = (u16::from_be_bytes([data[62], data[63]]) | 0x0001) & !0x0040;
                data[62..64].copy_from_slice(&flags.to_be_bytes());
            }
        }
        builder.add_raw(tag, data);
    }
    builder.build()
}

/// The family's normal-width regular face, named Book as DejaVu Sans names it.
fn book() -> Vec<u8> {
    face(&[(1, FAMILY), (2, "Book"), (4, "Widthtest Sans"), (6, "WidthtestSans")], 400, 5)
}

/// Its condensed regular face: a family of its own by its legacy names, with the style Book there,
/// and the Condensed style of the family by its typographic names, as DejaVu Sans Condensed is.
fn condensed() -> Vec<u8> {
    let records = [
        (1, "Widthtest Sans Condensed"),
        (2, "Book"),
        (4, "Widthtest Sans Condensed"),
        (6, "WidthtestSansCondensed"),
        (16, FAMILY),
        (17, "Condensed"),
    ];
    face(&records, 400, 4)
}

pub(crate) fn bold() -> Vec<u8> {
    face(&[(1, FAMILY), (2, "Bold"), (4, "Widthtest Sans Bold"), (6, "WidthtestSans-Bold")], 700, 5)
}

/// A database of the bundled fonts and `faces`, added in that order.
fn db(faces: &[fn() -> Vec<u8>]) -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    for f in faces {
        assert_eq!(db.add_font(f()), 1, "the test face loads");
    }
    db
}

/// The style of the face type set in `style` is drawn in, and how it matched.
fn drawn(db: &FontDb, style: &str) -> (String, FontMatch) {
    let (face, m) = db.resolve(FAMILY, style).expect("a face");
    assert_eq!(face.family, FAMILY);
    (face.style.clone(), m)
}

#[test]
fn regular_type_takes_the_normal_width_face_whichever_loaded_first() {
    for faces in [[condensed, book, bold], [book, condensed, bold], [bold, condensed, book]] {
        let db = db(&faces);
        for style in ["Regular", "", "Book"] {
            assert_eq!(drawn(&db, style), ("Book".to_string(), FontMatch::Exact), "{style:?}");
        }
        // Another name for a regular face takes the regular face too, as a substitute.
        for style in ["Roman", "Normal"] {
            assert_eq!(drawn(&db, style), ("Book".to_string(), FontMatch::Style), "{style:?}");
        }
        assert_eq!(db.closest_style(FAMILY).as_deref(), Some("Book"), "a style-less request");
        assert_eq!(drawn(&db, "Condensed"), ("Condensed".to_string(), FontMatch::Exact));
        assert_eq!(drawn(&db, "Bold"), ("Bold".to_string(), FontMatch::Exact));
    }
}

#[test]
fn a_regular_face_named_book_is_no_substitute_for_regular() {
    let db = db(&[book, bold]);
    assert_eq!(drawn(&db, "Regular"), ("Book".to_string(), FontMatch::Exact));
    // A style the family lacks is still a substitute.
    assert_eq!(drawn(&db, "Black"), ("Bold".to_string(), FontMatch::Style));
}

/// Only that way round: a family can have a Book face apart from its Regular, so Book asked of a
/// family with a Regular and no Book is a substitute.
#[test]
fn book_asked_of_a_family_without_one_is_a_substitute() {
    fn regular() -> Vec<u8> {
        face(&[(1, FAMILY), (2, "Regular"), (4, FAMILY), (6, "WidthtestSans-Regular")], 400, 5)
    }
    let db = db(&[regular, bold]);
    assert_eq!(drawn(&db, "Book"), ("Regular".to_string(), FontMatch::Style));
    assert_eq!(drawn(&db, "Regular"), ("Regular".to_string(), FontMatch::Exact));
}

/// The family's normal-width Light face.
pub(crate) fn light() -> Vec<u8> {
    face(&[(1, FAMILY), (2, "Light"), (4, "Widthtest Sans Light"), (6, "WidthtestSans-Light")], 300, 5)
}

#[test]
fn without_a_regular_face_the_nearest_stands_in_and_is_reported() {
    // A face of normal width before a condensed one, even of another weight.
    assert_eq!(drawn(&db(&[condensed, light]), "Regular"), ("Light".to_string(), FontMatch::Style));
    assert_eq!(drawn(&db(&[condensed]), "Regular"), ("Condensed".to_string(), FontMatch::Style));
}

/// Installed in a font folder, not added: found through the font catalog, as installed fonts are.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_installed_family_gives_regular_type_its_normal_width_face() {
    let dir = std::env::temp_dir().join(format!("vc-regular-style-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    for (file, bytes) in [("WidthtestSans.ttf", book()), ("WidthtestSansCondensed.ttf", condensed()), ("WidthtestSans-Bold.ttf", bold())] {
        std::fs::write(dir.join(file), bytes).expect("the test face is written");
    }
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    assert_eq!(db.closest_style(FAMILY).as_deref(), Some("Book"), "before the family loads");
    assert_eq!(drawn(&db, "Regular"), ("Book".to_string(), FontMatch::Exact));
    assert_eq!(db.closest_style(FAMILY).as_deref(), Some("Book"), "once it is loaded");
    let _ = std::fs::remove_dir_all(dir);
}

/// A condensed bold face, a family of its own by its legacy names.
fn condensed_bold() -> Vec<u8> {
    let records = [
        (1, "Widthtest Sans Condensed"),
        (2, "Bold"),
        (4, "Widthtest Sans Condensed Bold"),
        (6, "WidthtestSansCondensed-Bold"),
        (16, FAMILY),
        (17, "Condensed Bold"),
    ];
    face(&records, 700, 4)
}

#[test]
fn other_styles_still_go_by_weight_before_width() {
    assert_eq!(drawn(&db(&[book, condensed_bold]), "Semibold"), ("Condensed Bold".to_string(), FontMatch::Style));
}

/// A condensed face of the family named Book, loaded, and its normal-width Regular installed but
/// not loaded yet: type with no style is drawn in the Regular, the face Find Font names for it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_installed_nearer_face_wins_over_a_loaded_stand_in() {
    let dir = std::env::temp_dir().join(format!("vc-regular-style-nearer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    let regular = face(&[(1, FAMILY), (2, "Regular"), (4, FAMILY), (6, "WidthtestSans-Regular")], 400, 5);
    std::fs::write(dir.join("WidthtestSans-Regular.ttf"), regular).expect("the test face is written");
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let condensed_book = face(&[(1, FAMILY), (2, "Book"), (4, "Widthtest Sans Book"), (6, "WidthtestSans-Book")], 400, 4);
    assert_eq!(db.add_font(condensed_book), 1, "the test face loads");
    let closest = db.closest_style(FAMILY);
    assert_eq!(db.face(FAMILY, "").map(|f| f.style.clone()), closest.clone(), "the face drawn is the one Find Font names");
    assert_eq!(closest.as_deref(), Some("Regular"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A cataloged face whose style is loaded under another face (a condensed Book) isn't the face a
/// style-less lookup draws, so Find Font doesn't name it either.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn find_font_names_no_cataloged_face_whose_style_is_loaded() {
    let dir = std::env::temp_dir().join(format!("vc-regular-style-loaded-name-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    std::fs::write(dir.join("WidthtestSans.ttf"), book()).expect("the test face is written");
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let condensed_book = face(&[(1, FAMILY), (2, "Book"), (4, "Widthtest Sans Book"), (6, "WidthtestSans-Book")], 400, 4);
    assert_eq!(db.add_font(condensed_book), 1, "the test face loads");
    assert_eq!(db.add_font(light()), 1, "the test face loads");
    let named = db.closest_style(FAMILY);
    let drawn = db.face(FAMILY, "").map(|f| f.style.clone());
    assert_eq!(named, drawn, "Find Font names the face drawn");
    assert_eq!(drawn.as_deref(), Some("Light"));
    let _ = std::fs::remove_dir_all(dir);
}

/// The installed face nearest a style-less request after one whose style is loaded is loaded and
/// drawn, and Find Font names it.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn the_nearest_installed_face_whose_style_isnt_loaded_is_drawn() {
    let dir = std::env::temp_dir().join(format!("vc-regular-style-next-nearest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary folder");
    std::fs::write(dir.join("WidthtestSans.ttf"), book()).expect("the test face is written");
    std::fs::write(dir.join("WidthtestSans-Light.ttf"), light()).expect("the test face is written");
    let db = FontDb::with_font_dirs(vec![dir.clone()]);
    let condensed_book = face(&[(1, FAMILY), (2, "Book"), (4, "Widthtest Sans Book"), (6, "WidthtestSans-Book")], 400, 4);
    let extra_light = face(&[(1, FAMILY), (2, "ExtraLight"), (4, "Widthtest Sans ExtraLight"), (6, "WidthtestSans-ExtraLight")], 200, 5);
    assert_eq!(db.add_font(condensed_book), 1, "the test face loads");
    assert_eq!(db.add_font(extra_light), 1, "the test face loads");
    let named = db.closest_style(FAMILY);
    let drawn = db.face(FAMILY, "").map(|f| f.style.clone());
    assert_eq!(named, drawn, "Find Font names the face drawn");
    assert_eq!(db.closest_style(FAMILY), drawn, "and still does once the family is loaded");
    assert_eq!(drawn.as_deref(), Some("Light"));
    let _ = std::fs::remove_dir_all(dir);
}

/// A regular request takes an upright face before an italic of normal width: slant counts before
/// width.
#[test]
fn regular_type_takes_an_upright_face_before_an_italic_of_normal_width() {
    fn condensed_upright() -> Vec<u8> {
        face(&[(1, FAMILY), (2, "Condensed"), (4, "Widthtest Sans Condensed"), (6, "WidthtestSans-Condensed")], 400, 3)
    }
    fn italic() -> Vec<u8> {
        face_slanted(&[(1, FAMILY), (2, "Italic"), (4, "Widthtest Sans Italic"), (6, "WidthtestSans-Italic")], 400, 5, true)
    }
    for order in [[condensed_upright as fn() -> Vec<u8>, italic], [italic, condensed_upright]] {
        let db = db(&order);
        assert!(db.face(FAMILY, "Italic").is_some_and(|f| f.italic), "the italic test face reads as italic");
        for style in ["Regular", ""] {
            assert_eq!(drawn(&db, style), ("Condensed".to_string(), FontMatch::Style), "{style:?}");
        }
        assert_eq!(db.closest_style(FAMILY).as_deref(), Some("Condensed"));
    }
}
