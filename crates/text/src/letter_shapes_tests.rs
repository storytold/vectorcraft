use kurbo::{Affine, BezPath, Circle, Rect, Shape as _, Triangle};
use vectorcraft_doc::cancel::{self, CancelToken};

use super::*;
use crate::FontDb;

fn face(family: &str, style: &str) -> ShapedFace {
    ShapedFace { source: "test".into(), family: family.into(), style: style.into() }
}

/// The shapes of `text`'s letters in a font of the app.
fn letters(family: &str, style: &str, text: &str) -> Vec<Option<LetterShape>> {
    let db = FontDb::global();
    let face = db.face(family, style).unwrap();
    text.chars().map(|c| LetterShape::of(&db.outline_uncached(&face, face.glyph_for(c)), true)).collect()
}

/// A table of the app's own faces.
fn table() -> LetterShapes {
    let mut t = LetterShapes::default();
    for (family, style) in [("Source Sans 3", "Regular"), ("Source Sans 3", "Bold"), ("Source Serif 4", "Regular"), ("Inter", "Regular")] {
        assert!(t.add(face(family, style), &letters(family, style, CHARS)));
    }
    t
}

fn shapes(family: &str, style: &str, text: &str) -> Vec<LetterShape> {
    letters(family, style, text).into_iter().flatten().collect()
}

fn found(t: &LetterShapes, shapes: &[LetterShape]) -> Vec<(String, String)> {
    t.similar(shapes, 10, &|_| true).unwrap().0.into_iter().map(|s| (s.face.family.clone(), s.face.style.clone())).collect()
}

#[test]
fn a_shape_reads_the_same_wherever_it_lies_and_however_it_is_built() {
    let ring = |r: f64| {
        let mut p = Circle::new((0.0, 0.0), r).to_path(1e-4);
        p.extend(Circle::new((0.0, 0.0), r * 0.6).to_path(1e-4));
        p
    };
    let small = LetterShape::of(&ring(1.0), false).unwrap();
    let moved = Affine::translate((900.0, -40.0)) * Affine::scale(35.0) * ring(1.0);
    assert!(small.distance(&LetterShape::of(&moved, false).unwrap()) < 0.01);
    // Flattened to lines, and left open.
    let mut lines = BezPath::new();
    kurbo::flatten(ring(1.0), 1e-4, |el| {
        if !matches!(el, PathEl::ClosePath) {
            lines.push(el);
        }
    });
    assert!(small.distance(&LetterShape::of(&lines, false).unwrap()) < 0.01);
}

#[test]
fn the_fill_rule_and_the_proportion_change_a_shape() {
    let mut nested = Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1);
    nested.extend(Rect::new(2.0, 2.0, 8.0, 8.0).to_path(0.1));
    let (full, hollow) = (LetterShape::of(&nested, true).unwrap(), LetterShape::of(&nested, false).unwrap());
    assert!(full.distance(&hollow) > 0.1, "an even-odd counter is no ink");
    let square = LetterShape::of(&Rect::new(0.0, 0.0, 10.0, 10.0).to_path(0.1), true).unwrap();
    assert_eq!(full, square, "nested contours that run the same way fill the counter");
    let bar = LetterShape::of(&Rect::new(0.0, 0.0, 10.0, 40.0).to_path(0.1), true).unwrap();
    assert!(square.distance(&bar) > 0.1, "a bar is no square");
}

#[test]
fn what_has_no_area_is_no_shape() {
    let mut line = BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((10.0, 0.0));
    let mut infinite = Triangle::new((0.0, 0.0), (1.0, 0.0), (0.0, 1.0)).to_path(0.1);
    infinite.line_to((f64::INFINITY, 0.0));
    let mut long = BezPath::new();
    long.move_to((0.0, 0.0));
    for k in 0..=MAX_ELEMENTS {
        long.line_to((k as f64, (k % 2) as f64));
    }
    // A diagonal there and back has a box, and no area.
    let mut back = BezPath::new();
    back.move_to((0.0, 0.0));
    back.line_to((10.0, 10.0));
    for path in [BezPath::new(), line, infinite, back] {
        assert_eq!(LetterShape::of_with_limit(&path, true), (None, false));
    }
    assert_eq!(LetterShape::of_with_limit(&long, true), (None, true));
}

#[test]
fn letters_find_their_family_by_its_closest_face() {
    let t = table();
    assert_eq!(found(&t, &shapes("Source Sans 3", "Bold", "Rag"))[0], ("Source Sans 3".to_string(), "Bold".to_string()));
    let serif = found(&t, &shapes("Source Serif 4", "Regular", "Handgloves"));
    assert_eq!(serif[0], ("Source Serif 4".to_string(), "Regular".to_string()));
    let sans = found(&t, &shapes("Source Sans 3", "Regular", "Handgloves"));
    assert_eq!(sans.iter().filter(|f| f.0 == "Source Sans 3").count(), 1, "a family is listed once: {sans:?}");
}

#[test]
fn the_filter_and_the_count_leave_families_out() {
    let t = table();
    let text = shapes("Source Sans 3", "Regular", "Handgloves");
    let (others, truncated) = t.similar(&text, 10, &|f| f.family != "Source Sans 3").unwrap();
    assert!(!truncated);
    assert!(others.iter().all(|s| s.face.family != "Source Sans 3"), "{others:?}");
    assert!(t.similar(&text, 0, &|_| true).unwrap().0.is_empty());
}

#[test]
fn truncation_requires_leaving_out_another_different_shape() {
    let t = LetterShapes::default();
    let shape = |n: usize| {
        let mut values = [0; VALUES];
        // One step in either moment gives a distance greater than SAME_LETTER.
        values[1] = (n % 8) as i8 * 10;
        values[2] = (n / 8) as i8 * 10;
        LetterShape(values)
    };
    let mut shapes: Vec<_> = (0..MAX_SHAPES).map(shape).collect();
    shapes.push(shapes[0]);
    assert!(!t.similar(&shapes, 10, &|_| true).unwrap().1);
    shapes.push(shape(MAX_SHAPES));
    assert!(t.similar(&shapes, 10, &|_| true).unwrap().1);
}

#[test]
fn nothing_is_similar_to_few_letters_or_to_shapes_that_are_none() {
    let t = table();
    let aa = shapes("Source Sans 3", "Regular", "RaRaRa");
    assert_eq!(aa.len(), 6);
    assert!(found(&t, &aa).is_empty(), "two different letters");
    // Two dots with ever more air between them, which no letter is.
    let dots: Vec<LetterShape> = [3.0, 5.0, 7.0]
        .map(|x| {
            let mut p = Circle::new((0.0, 0.0), 1.0).to_path(1e-3);
            p.extend(Circle::new((x, x), 1.0).to_path(1e-3));
            LetterShape::of(&p, true).unwrap()
        })
        .to_vec();
    assert!(found(&t, &dots).is_empty());
}

#[test]
fn a_table_reads_back_and_damaged_bytes_are_refused() {
    let t = table();
    let bytes = t.to_bytes();
    assert_eq!(LetterShapes::from_bytes(&bytes).as_ref(), Some(&t));
    assert_eq!(LetterShapes::from_bytes(&bytes[..bytes.len() - 1]), None, "cut short");
    assert_eq!(LetterShapes::from_bytes(&bytes[..6]), None, "no names");
    let mut long = bytes.clone();
    long[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(LetterShapes::from_bytes(&long), None, "names past the end");
    let mut other = bytes.clone();
    other[3] = b'9';
    assert_eq!(LetterShapes::from_bytes(&other), None, "another format");
    let mut unsplit = bytes;
    let tab = unsplit.iter().position(|b| *b == b'\t').unwrap();
    unsplit[tab] = b' ';
    assert_eq!(LetterShapes::from_bytes(&unsplit), None, "a face without a style");
}

#[test]
fn faces_with_the_same_letters_are_kept_once() {
    let mut t = table();
    let faces = t.len();
    assert!(!t.add(face("Copy", "Regular"), &letters("Inter", "Regular", CHARS)));
    assert_eq!(t.len(), faces);
    // One letter less is another set.
    let mut fewer = letters("Inter", "Regular", CHARS);
    fewer[0] = None;
    assert!(t.add(face("Copy", "Regular"), &fewer));
}

/// Two styles that are nearly as close: the closest is listed wherever it is in the table.
#[test]
fn a_family_is_listed_by_its_closest_style_and_not_its_first() {
    let mut t = LetterShapes::default();
    let same = letters("Inter", "Regular", CHARS);
    let mut nearly = same.clone();
    // Without an A it is another set of letters, so both are kept.
    nearly[0] = None;
    nearly[CHARS.find('H').unwrap()].as_mut().unwrap().0[1] += 1;
    assert!(t.add(face("Kin", "Nearly"), &nearly) && t.add(face("Kin", "Same"), &same));
    assert_eq!(found(&t, &shapes("Inter", "Regular", "Handgloves")), [("Kin".to_string(), "Same".to_string())]);
}

#[test]
fn the_closer_family_wins_even_when_distances_are_nearly_equal() {
    let shape = |value| {
        let mut values = [0; VALUES];
        values[1] = value;
        LetterShape(values)
    };
    let text = [shape(0), shape(32), shape(64)];
    let mut t = LetterShapes::default();
    // The extra letter keeps the two faces distinct in the table.
    assert!(t.add(face("Farther", "Regular"), &[Some(shape(1)), Some(text[1]), Some(text[2]), Some(shape(96))]));
    assert!(t.add(face("Closer", "Regular"), &text.map(Some)));
    let (both, _) = t.similar(&text, 2, &|_| true).unwrap();
    let difference = (both[0].distance - both[1].distance).abs();
    assert!(difference > 0.0 && difference < ALIKE);
    let (first, _) = t.similar(&text, 1, &|_| true).unwrap();
    assert_eq!(first[0].face.family, "Closer");
}

#[test]
fn a_cancel_stops_the_search() {
    let (t, text) = (table(), shapes("Inter", "Regular", "Handgloves"));
    let token = CancelToken::new();
    token.cancel();
    assert_eq!(cancel::scope(&token, None, || t.similar(&text, 10, &|_| true)), Err(Cancelled));
}
