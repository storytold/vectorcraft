use std::sync::Arc;

use kurbo::{Affine, BezPath, Rect, Shape as _};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::Appearance;
use vectorcraft_render::effects::stroke_boundary;
use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, FontFace, build_file_font};

use super::super::Piece;
use super::super::touching::tests::piece;
use super::{Outsides, read, read_with_outside_limit, roundness};

/// A font whose H is two stems and a crossbar above their middle that ends inside them.
fn overlapping() -> (FontDb, Arc<FontFace>) {
    let db = FontDb::with_font_dirs(vec![]);
    let bars = [Rect::new(80.0, 0.0, 210.0, 700.0), Rect::new(490.0, 0.0, 620.0, 700.0), Rect::new(170.0, 330.0, 530.0, 470.0)];
    let outline: BezPath = bars.iter().flat_map(|bar| bar.to_path(0.1)).collect();
    let info = FileFontInfo {
        family: "Retype Outside".into(),
        style: "Regular".into(),
        postscript: "RetypeOutside-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        fs_type: None,
    };
    let font = build_file_font(&info, &[FileGlyph { ch: 'H', outline, advance: 700.0 }]).unwrap();
    assert_eq!(db.add_font(font), 1);
    let face = db.face("Retype Outside", "Regular").unwrap();
    (db, face)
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
        let Outsides { found, limited, limited_unmatched, .. } = matched(&[outline(&shape, false), outline(&shape, true)], true);
        assert!(!limited && !limited_unmatched);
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
        assert_eq!(outsides.limited_unmatched, !matches);
        // Only the piece compared can miss the glyphs left out, and it does not once it reads as united letters.
        let beside = |united: &[usize]| outsides.limited_beside(&united.iter().copied().collect());
        assert_eq!([beside(&[]), beside(&[1]), beside(&[0])], [true, true, false]);
    }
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
