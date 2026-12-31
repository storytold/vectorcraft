//! Fonts compiled in deflated: listed, looked up and measured without unpacking, and unpacked once
//! when text is set in them.

use craft_fonts_build::PackedFont;
use kurbo::Point;
use vectorcraft_doc::{CharStyle, TextObject};

use crate::craft_fonts::StaticFont;
use crate::test_fonts::{VARIABLE_FAMILY, limited_font, variable_font};
use crate::*;

const FAMILY: &str = "Packed Test Sans";

fn leak(font: PackedFont) -> &'static PackedFont {
    Box::leak(Box::new(font))
}

pub(super) fn pack(file: &[u8]) -> &'static PackedFont {
    leak(PackedFont::leaked(file).expect("the font packs"))
}

/// A database with the built-in fonts and `font`, loaded as a built-in one is.
pub(super) fn db_with(font: &'static PackedFont) -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_system_fallback(false);
    let mut faces = Vec::new();
    db.load_bundled_file(
        StaticFont::Packed(font),
        &mut faces,
        #[cfg(not(target_arch = "wasm32"))]
        &crate::font_folder::FOLDER,
    );
    db.write_faces().extend(faces);
    db
}

fn set_in(db: &FontDb, family: &str, style: &str, text: &str) -> TextLayout {
    let style = CharStyle { font_family: family.into(), font_style: style.into(), size: 20.0, ..CharStyle::default() };
    layout(db, &TextObject::point(Point::ZERO, text, style))
}

fn drawn(layout: &TextLayout) -> Vec<(u32, f64, kurbo::BezPath)> {
    layout.glyphs.iter().map(|g| (g.gid, g.advance, g.outline.clone())).collect()
}

/// What menus, lookups by name and fallback for a missing character ask of a face.
#[test]
fn a_packed_font_is_listed_and_measured_without_unpacking() {
    let file = variable_font().expect("the test font builds");
    let font = pack(&file);
    let packed = db_with(font);
    let whole = FontDb::with_font_dirs(vec![]);
    whole.add_font(file);

    assert_eq!(packed.styles(VARIABLE_FAMILY), whole.styles(VARIABLE_FAMILY));
    let [a, b] = [&packed, &whole].map(|db| db.face(VARIABLE_FAMILY, "Bold").expect("the test font has a Bold"));
    assert_eq!((a.vertical_metrics(), a.x_height(), a.cap_height()), (b.vertical_metrics(), b.x_height(), b.cap_height()));
    assert_eq!((a.line_gap(), a.win_ascent_descent(), a.weight), (b.line_gap(), b.win_ascent_descent(), b.weight));
    assert_eq!((a.axes(), a.variations()), (b.axes(), b.variations()));
    assert_eq!((a.postscript_names(), a.version.clone()), (b.postscript_names(), b.version.clone()));
    assert_eq!((a.outline_format(), a.embedding(), a.glyph_count()), (b.outline_format(), b.embedding(), b.glyph_count()));
    assert_eq!(a.chars(), b.chars());
    assert_eq!(a.unencoded_glyphs(), b.unencoded_glyphs());
    assert!(a.covers('A') && !a.covers('\u{0E01}'));
    assert!(packed.catalog().families().iter().any(|family| family == VARIABLE_FAMILY), "font pickers list it");
    // Text that another font draws leaves it packed.
    set_in(&packed, FALLBACK_FAMILY, "Regular", "Another font");
    assert!(!font.is_unpacked());
}

/// Text in the instances of a packed variable font draws as with the font file itself.
#[test]
fn text_in_a_packed_font_draws_as_in_the_font_file() {
    let file = variable_font().expect("the test font builds");
    let font = pack(&file);
    let packed = db_with(font);
    let whole = FontDb::with_font_dirs(vec![]);
    whole.add_font(file.clone());
    let [regular, bold] = ["Regular", "Bold"].map(|style| {
        let glyphs = drawn(&set_in(&packed, VARIABLE_FAMILY, style, "AVAIn"));
        assert_eq!(glyphs, drawn(&set_in(&whole, VARIABLE_FAMILY, style, "AVAIn")), "{style}");
        glyphs
    });
    assert_ne!(regular, bold, "the instances draw at their own weights");
    assert_eq!(font.bytes(), Ok(file.as_slice()));

    // The faces, the font pickers and exports share the one unpacked copy.
    let unpacked = font.bytes().unwrap().as_ptr();
    let face = packed.face(VARIABLE_FAMILY, "Bold").unwrap();
    assert_eq!(face.file_data().as_ptr(), unpacked);
    let cataloged = packed.catalog().faces().iter().find(|f| f.family == VARIABLE_FAMILY).cloned().expect("the catalog lists it");
    assert_eq!(packed.catalog().face_data(&cataloged).expect("its data").bytes().as_ptr(), unpacked);
}

/// A font picker's preview unpacks a font that no text uses yet.
#[test]
fn the_catalog_unpacks_a_font_when_its_file_is_asked_for() {
    let file = limited_font(FAMILY, "PackedTestSans-Regular", "ab").expect("the test font builds");
    let font = pack(&file);
    let db = db_with(font);
    let face = db.catalog().faces().iter().find(|f| f.family == FAMILY).cloned().expect("the catalog lists it");
    assert!(!font.is_unpacked());
    assert_eq!(db.catalog().face_data(&face).expect("its data").bytes(), file);
    assert!(font.is_unpacked());
}

/// A subset for a PDF or SVG file is made from the unpacked font.
#[test]
fn a_packed_font_is_embedded_with_its_outlines() {
    let file = limited_font(FAMILY, "PackedTestSans-Regular", "ab").expect("the test font builds");
    let db = db_with(pack(&file));
    let whole = FontDb::with_font_dirs(vec![]);
    whole.add_font(file);
    let [packed, whole] = [&db, &whole].map(|db| db.face(FAMILY, "Regular").unwrap().embed(&['a']).expect("its license allows it").data);
    assert_eq!(packed, whole);
}

/// Text in a font whose stored data is damaged is laid out without its glyphs.
#[test]
fn a_damaged_packed_font_draws_nothing_and_does_not_panic() {
    let file = limited_font(FAMILY, "PackedTestSans-Regular", "ab").expect("the test font builds");
    let font = leak(PackedFont::new(pack(&file).metadata(), b"\xff", &[], file.len()));
    let db = db_with(font);
    let set = set_in(&db, FAMILY, "Regular", "ab");
    assert_eq!(set.lines.len(), 1);
    assert!(set.glyphs.iter().all(|g| g.outline.elements().is_empty() && g.advance.is_finite()));
    let face = db.face(FAMILY, "Regular").expect("the font is still listed");
    assert!(face.file_data().is_empty());
    assert!(face.embed(&['a']).is_none());
    let cataloged = db.catalog().faces().iter().find(|f| f.family == FAMILY).cloned().expect("the catalog lists it");
    assert!(db.catalog().face_data(&cataloged).is_err());
}

#[test]
fn a_packed_font_with_unreadable_metadata_is_skipped_without_unpacking() {
    let font = leak(PackedFont::new(b"invalid metadata", b"\xff", &[], 1024));
    let db = db_with(font);
    let baseline = FontDb::with_font_dirs(vec![]);
    baseline.set_system_fallback(false);

    assert_eq!(db.families(), baseline.families());
    assert_eq!(db.catalog().faces().len(), baseline.catalog().faces().len());
    assert!(!font.is_unpacked());
}

/// The build stores `assets/fonts` files so that they unpack to the same bytes: Source Sans 3 Regular in every build,
/// and the others where there is no font folder.
#[test]
#[cfg(all(feature = "bundled-fonts", not(target_arch = "wasm32")))]
fn the_build_packs_the_bundled_fonts() {
    let packed = crate::craft_fonts::BUNDLED_FONTS;
    let others = if cfg!(embedded_fonts) { crate::font_folder::list::BUNDLED_FONTS.len() } else { 0 };
    assert_eq!(packed.len(), 1 + others);
    assert!(packed.iter().all(|face| face.font.bytes().is_ok_and(|file| skrifa::FontRef::new(file).is_ok())));
    let face = packed.first().expect("every build compiles in Source Sans 3 Regular");
    assert_eq!((face.family, face.style), ("SourceSans3", "Regular"));
    assert_eq!(face.font.bytes(), Ok(include_bytes!("../../../../assets/fonts/SourceSans3-Regular.ttf").as_slice()));
    assert!(face.font.metadata().len() * 2 < face.font.size(), "the outlines and layout are in the deflated part");
}
