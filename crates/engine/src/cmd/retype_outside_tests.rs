use std::sync::Arc;

use kurbo::{Affine, BezPath, Rect, Shape as _};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Appearance;
use vectorcraft_render::effects::stroke_boundary;
use vectorcraft_text::retype::MAX_FACES;
use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, FontFace, build_file_font};

use super::super::Piece;
use super::super::fonts::{Hit, Listed, rank_listed};
use super::super::installed::{Sought, search_every, search_for, search_outsides_within};
use super::super::touching::tests::piece;
use super::{ByFace, Outsides, read, read_with_outside_limit, roundness};

const FAMILY: &str = "Retype Outside";

/// A font whose H is two stems and a crossbar above their middle that ends inside them.
fn font() -> Vec<u8> {
    font_of(FAMILY, &[letter_h()])
}

/// The H of [`font`].
fn letter_h() -> FileGlyph {
    let bars = [Rect::new(80.0, 0.0, 210.0, 700.0), Rect::new(490.0, 0.0, 620.0, 700.0), Rect::new(170.0, 330.0, 530.0, 470.0)];
    FileGlyph { ch: 'H', outline: bars.iter().flat_map(|bar| bar.to_path(0.1)).collect(), advance: 700.0 }
}

/// A font named `family` with these glyphs, in this order.
fn font_of(family: &str, glyphs: &[FileGlyph]) -> Vec<u8> {
    let info = FileFontInfo {
        family: family.into(),
        style: "Regular".into(),
        postscript: format!("{}-Regular", family.replace(' ', "")),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    build_file_font(&info, glyphs).unwrap()
}

/// A database with [`font`] loaded.
fn overlapping() -> (FontDb, Arc<FontFace>) {
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(font()), 1);
    let face = db.face(FAMILY, "Regular").unwrap();
    (db, face)
}

/// A database with [`font`] installed and not loaded, its file in a folder of its own.
fn installed(tag: &str) -> FontDb {
    installed_font(tag, font())
}

/// [`installed`] with the font `data`.
fn installed_font(tag: &str, data: Vec<u8>) -> FontDb {
    let dir = vectorcraft_testkit::temp_dir(&format!("retype-outside-{tag}"));
    std::fs::write(dir.join("RetypeOutside-Regular.ttf"), data).unwrap();
    FontDb::with_font_dirs(vec![dir])
}

/// A square of a font, under `ch`.
fn square(ch: char) -> FileGlyph {
    FileGlyph { ch, outline: Rect::new(0.0, 0.0, 500.0, 500.0).to_path(0.1), advance: 500.0 }
}

/// A font named `Retype Late` whose H comes after `before` squares.
fn late_font(before: usize) -> Vec<u8> {
    let mut glyphs: Vec<FileGlyph> = ('\u{4E00}'..).take(before).map(square).collect();
    glyphs.push(letter_h());
    font_of("Retype Late", &glyphs)
}

/// A database with a loaded font whose H comes after as many glyphs as a search draws of a font, its face, and the
/// outside of its H as an outline with a stroke.
pub(in super::super) fn loaded_with_late_outline() -> (FontDb, Arc<FontFace>, Piece) {
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(late_font(super::MAX_DRAWN_OF_FACE)), 1);
    let face = db.face("Retype Late", "Regular").unwrap();
    (db, face, outline(&outside_of_h(), true))
}

/// The outside of the H of [`font`], 28 points high.
fn outside_of_h() -> BezPath {
    let (db, face) = overlapping();
    Affine::translate((50.0, 90.0)) * Affine::scale(0.04) * stroke_boundary(&db.outline_uncached(&face, face.glyph_for('H'))).unwrap()
}

/// A database with [`font`] loaded, its face, and the outside of its H as an outline with a stroke and one without.
pub(in super::super) fn loaded_with_outlines() -> (FontDb, Arc<FontFace>, [Piece; 2]) {
    let (db, face) = overlapping();
    let shape = outside_of_h();
    (db, face, [true, false].map(|stroked| outline(&shape, stroked)))
}

/// The outline `path`, with a stroke or without.
fn outline(path: &BezPath, stroked: bool) -> Piece {
    let stroke = if stroked { Paint::solid(Color::BLACK) } else { Paint::None };
    let appearance = Appearance::basic(Paint::solid(Color::WHITE), stroke, 1.0);
    Piece { image: None, nonzero: true, appearance, ..piece(0, path.clone()) }
}

#[test]
fn a_stroked_shape_that_is_the_outside_of_a_glyph_is_that_glyph() {
    let (db, face) = overlapping();
    let glyph = db.outline_uncached(&face, face.glyph_for('H'));
    let outside = stroke_boundary(&glyph).unwrap();
    let contours = |path: &BezPath| path.subpaths().count();
    assert_eq!((contours(&glyph), contours(&outside)), (3, 1));
    for turn in [0.0, 0.7] {
        let shape = Affine::translate((50.0, 90.0)) * Affine::rotate(turn) * Affine::scale(0.04) * outside.clone();
        let matched = |pieces: &[Piece], open: bool| read(&db, pieces, |_| open, std::slice::from_ref(&face), None).unwrap();
        let Outsides { found, limited, .. } = matched(&[outline(&shape, false), outline(&shape, true)], true);
        assert!(!limited);
        let [(1, glyphs)] = found.as_slice() else { panic!("the stroked shape alone: {} found", found.len()) };
        assert_eq!((glyphs[0].ch, glyphs[0].exact), ('H', true));
        assert!((glyphs[0].scale - 0.04).abs() < 1e-5 && (glyphs[0].angle - turn).abs() < 1e-4, "{} {}", glyphs[0].scale, glyphs[0].angle);
        assert!(glyphs[0].origin.distance((50.0, 90.0).into()) < 1e-2, "{:?}", glyphs[0].origin);
        assert_eq!(matched(&[outline(&shape, true)], false).found.len(), 0, "a shape that matches already");
    }
}

#[test]
fn a_limit_can_skip_glyphs_after_every_outline_matches() {
    let (db, face) = overlapping();
    let shape = stroke_boundary(&db.outline_uncached(&face, face.glyph_for('H'))).unwrap();
    let pieces = [outline(&shape, true)];
    let faces = [face.clone(), face];
    for (max_outsides, matches) in [(1, true), (0, false)] {
        let outsides = read_with_outside_limit(&db, &pieces, |_| true, &faces, None, max_outsides).unwrap();
        assert_eq!(outsides.holds(0), matches);
        assert!(outsides.limited);
        let mut found = [vec![]];
        outsides.fill(&mut found);
        assert_eq!(outsides.limited_unmatched(&found), !matches);
        // A comparison with other fonts that matches the piece leaves nothing for the limit to miss.
        let mut both = outsides;
        both.extend(read(&db, &pieces, |i| !both.holds(i), &faces, None).unwrap());
        both.fill(&mut found);
        assert_eq!((both.limited, both.limited_unmatched(&found)), (true, false));
        let outsides = both;
        // Only the piece compared can miss the glyphs left out, and it does not once it reads as united letters.
        let beside = |united: &[usize]| outsides.limited_beside(&united.iter().copied().collect());
        assert_eq!([beside(&[]), beside(&[1]), beside(&[0])], [true, true, false]);
    }
}

/// The H comes after more glyphs than an equal share of the glyphs drawn for as many fonts as one command compares.
#[test]
fn a_late_glyph_of_one_of_many_fonts_is_compared() {
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(late_font(super::MAX_DRAWN / MAX_FACES + 1)), 1);
    assert_eq!(db.add_font(font_of("Retype Square", &[square('A')])), 1);
    let [late, plain] = ["Retype Late", "Retype Square"].map(|family| db.face(family, "Regular").unwrap());
    let mut faces = vec![plain; MAX_FACES - 1];
    faces.push(late);
    let outsides = read(&db, &[outline(&outside_of_h(), true)], |_| true, &faces, None).unwrap();
    let matched: Vec<(&str, char)> = outsides.found.iter().flat_map(|(_, glyphs)| glyphs).map(|m| (m.face.family.as_str(), m.ch)).collect();
    assert_eq!((matched, outsides.limited), (vec![("Retype Late", 'H')], false));
}

/// The search for `type.retype` can hand in more fonts than one index holds.
#[test]
fn every_font_past_the_faces_of_one_index_is_compared() {
    let db = FontDb::with_font_dirs(vec![]);
    let families: Vec<String> = (0..=MAX_FACES).map(|i| format!("Retype Many {i:03}")).collect();
    let load = |family: &String| {
        assert_eq!(db.add_font(font_of(family, &[letter_h()])), 1);
        db.face(family, "Regular").unwrap()
    };
    let faces: Vec<Arc<FontFace>> = families.iter().map(load).collect();
    let outsides = read(&db, &[outline(&outside_of_h(), true)], |_| true, &faces, None).unwrap();
    let matched: Vec<&str> = outsides.found.iter().flat_map(|(_, glyphs)| glyphs).map(|m| m.face.family.as_str()).collect();
    assert_eq!((matched, outsides.limited), (families.iter().map(String::as_str).collect(), false));
}

/// Its H comes after as many glyphs as the search draws of a font.
#[test]
fn a_search_notes_the_installed_font_whose_outsides_it_leaves_partly_compared() {
    let shape = outside_of_h();
    let sought = Sought { stroked: true, ..Sought::unpainted(&shape, &[]) };
    let db = installed_font("search-late", late_font(super::MAX_DRAWN_OF_FACE));
    let found = search_for(&db, &[sought], 0.0, false).unwrap();
    assert_eq!((found.faces.len(), found.read, found.skipped, found.outsides_left.len()), (0, 1, 1, 1));
}

#[test]
fn a_search_of_the_installed_fonts_finds_the_font_whose_glyph_has_a_stroked_shape_as_its_outside() {
    let shape = outside_of_h();
    for (stroked, every) in [(true, false), (true, true), (false, false), (false, true)] {
        let db = installed(&format!("search-{stroked}-{every}"));
        let sought = Sought { stroked, ..Sought::unpainted(&shape, &[]) };
        let found = search_for(&db, &[sought], 0.0, every).unwrap();
        let families: Vec<&str> = found.faces.iter().map(|f| f.family.as_str()).collect();
        assert_eq!(families, if stroked { vec![FAMILY] } else { vec![] }, "stroked: {stroked}, every: {every}");
        assert_eq!((found.read, found.skipped), (1, 0), "stroked: {stroked}, every: {every}");
        let loaded = db.loaded_faces().iter().any(|f| f.family == FAMILY);
        assert_eq!(loaded, stroked, "only a font that is found is loaded");
    }
}

/// A database with these fonts installed and not loaded, read in the order of their sizes.
fn installed_fonts(tag: &str, fonts: &[(&str, Vec<u8>)]) -> FontDb {
    let dir = vectorcraft_testkit::temp_dir(&format!("retype-outside-{tag}"));
    for (family, data) in fonts {
        std::fs::write(dir.join(format!("{}-Regular.ttf", family.replace(' ', ""))), data).unwrap();
    }
    FontDb::with_font_dirs(vec![dir])
}

/// The families of `faces`, in their order.
fn families(faces: &[Arc<FontFace>]) -> Vec<&str> {
    faces.iter().map(|f| f.family.as_str()).collect()
}

/// The glyphs of a font with `glyph` after as many `squares`, which make its file larger.
fn after(squares: usize, glyph: FileGlyph) -> Vec<FileGlyph> {
    ('\u{4E00}'..).take(squares).map(square).chain([glyph]).collect()
}

/// An H whose outline is the outside of [`letter_h`].
fn whole_h() -> FileGlyph {
    FileGlyph { outline: stroke_boundary(&letter_h().outline).unwrap(), ..letter_h() }
}

/// A T on its side: a stem and a bar that starts inside it.
fn letter_t() -> FileGlyph {
    let bars = [Rect::new(80.0, 0.0, 210.0, 700.0), Rect::new(170.0, 330.0, 530.0, 470.0)];
    FileGlyph { ch: 'T', outline: bars.iter().flat_map(|bar| bar.to_path(0.1)).collect(), advance: 700.0 }
}

/// The outside of [`letter_t`] as a page has it: 28 points high, with y down.
fn outside_of_t() -> BezPath {
    Affine::scale_non_uniform(0.04, -0.04) * stroke_boundary(&letter_t().outline).unwrap()
}

/// As many fonts as a list holds have one shape as an outside, and the font read after them has the other. The last one
/// has the first shape as a glyph, so those many take no place.
#[test]
fn a_font_read_after_many_that_give_way_is_listed() {
    let shapes = [outside_of_h(), outside_of_t()];
    let sought = shapes.each_ref().map(|path| Sought { stroked: true, ..Sought::unpainted(path, &[]) });
    let names: Vec<String> = (0..MAX_FACES).map(|i| format!("Retype Many {i:03}")).collect();
    let mut fonts: Vec<(&str, Vec<u8>)> = names.iter().map(|name| (name.as_str(), font_of(name, &[letter_h()]))).collect();
    fonts.push(("Retype Other", font_of("Retype Other", &after(50, letter_t()))));
    fonts.push(("Retype Exact", font_of("Retype Exact", &after(200, whole_h()))));
    assert!(fonts.is_sorted_by_key(|(_, data)| data.len()), "the smaller file is read first");
    let db = installed_fonts("many", &fonts);
    let found = search_every(&db, &sought, &[], 2, None, &|_| true).unwrap();
    assert_eq!((families(&found.faces), found.read, found.skipped), (vec!["Retype Exact", "Retype Other"], fonts.len(), 0));
}

/// The list has room for one font. The font with the shape as a glyph takes it, whichever of the two is read first, and
/// the other font takes it when the list turns that font down.
#[test]
fn a_font_with_the_stroked_shape_as_a_glyph_comes_before_one_with_it_as_an_outside() {
    const EXACT: &str = "Retype Exact";
    let shape = outside_of_h();
    let sought = Sought { stroked: true, ..Sought::unpainted(&shape, &[]) };
    for (outside_first, takes_exact) in [(true, true), (false, true), (true, false), (false, false)] {
        let (before_outside, before_exact) = if outside_first { (0, 200) } else { (200, 0) };
        let overlapping = font_of(FAMILY, &after(before_outside, letter_h()));
        let whole = font_of(EXACT, &after(before_exact, whole_h()));
        assert_eq!(overlapping.len() < whole.len(), outside_first, "the smaller file is read first");
        let db = installed_fonts(&format!("places-{outside_first}-{takes_exact}"), &[(FAMILY, overlapping), (EXACT, whole)]);
        let found = search_every(&db, &[sought], &[], 1, None, &|f| takes_exact || f.family != EXACT).unwrap();
        let case = format!("outside read first: {outside_first}, the other listed: {takes_exact}");
        assert_eq!(families(&found.faces), [if takes_exact { EXACT } else { FAMILY }], "{case}");
        let loaded = db.loaded_faces().iter().any(|f| f.family == FAMILY);
        assert_eq!(loaded, !takes_exact, "only a font that is found is loaded; {case}");
    }
}

/// Of two fonts whose glyph has the shape as its outside, the one that no place is left for counts as skipped.
#[test]
fn a_font_found_by_an_outside_past_the_list_counts_as_skipped() {
    let shape = outside_of_h();
    let sought = Sought { stroked: true, ..Sought::unpainted(&shape, &[]) };
    let second = font_of("Retype Second", &[letter_h(), square('A')]);
    for (places, listed, skipped) in [(1, vec![FAMILY], 1), (2, vec![FAMILY, "Retype Second"], 0)] {
        let db = installed_fonts(&format!("past-{places}"), &[(FAMILY, font()), ("Retype Second", second.clone())]);
        let found = search_every(&db, &[sought], &[], places, None, &|_| true).unwrap();
        assert_eq!((families(&found.faces), found.read, found.skipped), (listed, 2, skipped), "{places}");
    }
}

/// The first font has one shape as a glyph and the other as an outside.
#[test]
fn a_font_listed_for_an_exact_match_frees_space_for_an_outside_match() {
    const SECOND: &str = "Retype Second";
    let shapes = [outside_of_h(), outside_of_t()];
    let sought = shapes.each_ref().map(|path| Sought { stroked: true, ..Sought::unpainted(path, &[]) });
    let first = font_of(FAMILY, &[whole_h(), letter_t()]);
    let second = font_of(SECOND, &after(50, letter_t()));
    assert!(first.len() < second.len(), "the first font is read first");
    let db = installed_fonts("bytes-exact", &[(FAMILY, first), (SECOND, second)]);
    let found = search_outsides_within(&db, &sought, &[], 0).unwrap();
    assert_eq!((families(&found.faces), found.read, found.skipped), (vec![FAMILY, SECOND], 2, 0));
}

#[test]
fn a_font_found_by_an_outside_past_the_byte_limit_counts_as_skipped() {
    const SECOND: &str = "Retype Second";
    let shape = outside_of_h();
    let sought = [Sought { stroked: true, ..Sought::unpainted(&shape, &[]) }];
    let first = font();
    let second = font_of(SECOND, &[letter_h(), square('A')]);
    assert!(first.len() < second.len(), "the first font is read first");
    let cases = [(Some(0), vec![FAMILY], 1), (Some(second.len() as u64), vec![FAMILY], 1), (None, vec![FAMILY, SECOND], 0)];
    for (limit, listed, skipped) in cases {
        let db = installed_fonts(&format!("bytes-{limit:?}"), &[(FAMILY, first.clone()), (SECOND, second.clone())]);
        let found = match limit {
            Some(bytes) => search_outsides_within(&db, &sought, &[], bytes),
            None => search_every(&db, &sought, &[], 2, None, &|_| true),
        }
        .unwrap();
        assert_eq!((families(&found.faces), found.read, found.skipped), (listed, 2, skipped), "limit: {limit:?}");
    }
}

/// The second font has no room by its outside, and is listed by the traced letter it alone has.
#[test]
fn a_font_listed_for_a_traced_letter_counts_as_compared() {
    const SECOND: &str = "Retype Second";
    let shape = outside_of_h();
    let sought = [Sought { stroked: true, ..Sought::unpainted(&shape, &[]) }];
    let letter = outside_of_t();
    let whole_t = FileGlyph { outline: stroke_boundary(&letter_t().outline).unwrap(), ..letter_t() };
    let first = font();
    let second = font_of(SECOND, &[letter_h(), whole_t]);
    assert!(first.len() < second.len(), "the first font is read first");
    let db = installed_fonts("bytes-letter", &[(FAMILY, first), (SECOND, second)]);
    let found = search_outsides_within(&db, &sought, &[&letter], 0).unwrap();
    assert_eq!((families(&found.faces), found.read, found.skipped), (vec![FAMILY, SECOND], 2, 0));
}

/// The list of fonts and the type set both take the font found, which nothing had loaded.
#[test]
fn a_stroked_letter_takes_the_installed_font_whose_glyph_it_is_the_outside_of() {
    let d = vectorcraft_doc::Document::new(600.0, 400.0);
    let piece = outline(&outside_of_h(), true);

    let db = installed("list");
    let listed = super::super::fonts::rank_pieces(&db, &d, (vec![piece.clone()], false), None, true, None, None).unwrap();
    let fonts: Vec<(&str, usize)> = listed.ranked.iter().map(|font| (font.face().family.as_str(), font.hits().len())).collect();
    assert_eq!(fonts, [(FAMILY, 1)], "the font alone, once");

    let db = installed("type");
    let asked = super::super::Asked::new(&serde_json::json!({})).unwrap();
    let matched = super::super::match_shapes(&db, &d, (vec![piece], false, vec![]), &asked, None, true).unwrap();
    let glyphs: Vec<(&str, char)> = matched.found.iter().flatten().flatten().map(|m| (m.face.family.as_str(), m.ch)).collect();
    assert_eq!(glyphs, [(FAMILY, 'H')]);
}

/// The font found by the outside of its H comes after as many loaded fonts as one index holds. An outline close to its T,
/// with the bar 10 units higher, matches it nearly.
#[test]
fn a_font_found_past_the_faces_of_one_index_is_compared_nearly() {
    let whole_t = FileGlyph { outline: stroke_boundary(&letter_t().outline).unwrap(), ..letter_t() };
    let db = installed_font("near", font_of(FAMILY, &[letter_h(), whole_t]));
    let load = |i: usize| {
        let family = format!("Retype Many {i:03}");
        assert_eq!(db.add_font(font_of(&family, &[square('A')])), 1);
        db.face(&family, "Regular").unwrap()
    };
    let faces: Vec<Arc<FontFace>> = (0..MAX_FACES).map(load).collect();
    let bars = [Rect::new(80.0, 0.0, 210.0, 700.0), Rect::new(170.0, 340.0, 530.0, 480.0)];
    let overlapping: BezPath = bars.iter().flat_map(|bar| bar.to_path(0.1)).collect();
    let close = Affine::scale_non_uniform(0.04, -0.04) * stroke_boundary(&overlapping).unwrap();
    let outside = outside_of_h();
    let stroked = [Hit::address(&outside)].into();
    let listed = Listed { shapes: &[&outside, &close], letters: &[], stroked: &stroked };
    let (ranked, found, ..) = rank_listed(&db, faces, &listed, None, true, None).unwrap();
    assert_eq!(families(&found.faces), [FAMILY]);
    let hits: Vec<(&str, usize)> = ranked.iter().map(|font| (font.face().family.as_str(), font.hits().len())).collect();
    assert_eq!(hits, [(FAMILY, 1)], "the near match of the second outline");
}

#[test]
fn an_installed_font_counts_as_compared_only_when_every_glyph_is() {
    let (db, face) = overlapping();
    let shape = outside_of_h();
    let shapes = [Sought { stroked: true, ..Sought::unpainted(&shape, &[]) }];
    let fits = |drawn: Option<usize>, attempts: Option<usize>, open: bool| {
        let mut outsides = ByFace::new(&shapes);
        outsides.drawn = drawn.unwrap_or(outsides.drawn);
        outsides.attempts = attempts.unwrap_or(outsides.attempts);
        outsides.fits(&db, &face, &shapes, None, |_| open).unwrap()
    };
    assert_eq!(fits(None, None, true), (vec![0], true));
    assert_eq!(fits(Some(0), None, true), (vec![], false), "no glyph left to draw");
    assert_eq!(fits(None, Some(0), true), (vec![], false), "no outside left to work out");
    assert_eq!(fits(Some(0), Some(0), false), (vec![], true), "a shape found already");
}

#[test]
fn exact_matches_stay_and_near_ones_give_way() {
    let (db, face) = overlapping();
    let shape = stroke_boundary(&db.outline_uncached(&face, face.glyph_for('H'))).unwrap();
    let outsides = read(&db, &[outline(&shape, true)], |_| true, std::slice::from_ref(&face), None).unwrap();
    let as_glyph = |ch: char, exact: bool| {
        let mut m = outsides.found[0].1[0].clone();
        (m.ch, m.exact) = (ch, exact);
        m
    };
    for (before, after) in [(vec![], 'H'), (vec![vec![as_glyph('X', false)]], 'H'), (vec![vec![as_glyph('X', true)]], 'X')] {
        let mut found = vec![before];
        outsides.fill(&mut found);
        assert_eq!(found[0].iter().flatten().map(|m| m.ch).collect::<String>(), after.to_string());
    }
    assert_eq!([outsides.holds(0), outsides.holds(1)], [true, false]);
}

#[test]
fn a_shape_and_its_outside_have_one_roundness() {
    let (db, face) = overlapping();
    let glyph = db.outline_uncached(&face, face.glyph_for('H'));
    let own = roundness(&glyph).unwrap();
    let moved = Affine::rotate(0.4) * Affine::scale(0.03) * stroke_boundary(&glyph).unwrap();
    assert!((roundness(&moved).unwrap() - own).abs() < 1e-3 * own);
    for corner in [0.0, 9e8] {
        let square = roundness(&Rect::new(corner, corner, corner + 10.0, corner + 10.0).to_path(0.1)).unwrap();
        assert!((square - 0.0625).abs() < 1e-12, "{square} at {corner}");
    }
    assert_eq!(roundness(&BezPath::new()), None);
}
