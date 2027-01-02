//! Joined (cursive) type on a curved path: neighbouring glyphs must meet where they join. The gap
//! between one glyph's edge and the next one's, at the baseline and at the height of the joining
//! stroke, is the measure. Fonts are installed ones (none is kept in the repository): the tests
//! that need an Arabic font say so and stop without one.
use crate::*;
use kurbo::{BezPath, Point, Shape};
use std::sync::Arc;
use vectorcraft_doc::{CharStyle, TextKind};

fn arabic_face() -> Option<Arc<FontFace>> {
    let db = FontDb::global();
    ["Noto Sans Arabic", "Arial", "Geeza Pro"]
        .into_iter()
        .filter_map(|name| db.face(name, "Regular"))
        .find(|f| ['س', 'ل', 'ة', 'م', 'ت', 'ص'].iter().all(|c| f.covers(*c)))
}

/// A circle of radius `r` round the origin, one closed path.
fn circle(r: f64) -> craft_geom::PathData {
    craft_geom::PathData::from_bezpath(&kurbo::Circle::new((0.0, 0.0), r).to_path(1e-3))
}

/// A circle of radius `r` run the other way (clockwise): type on it stands on the inside, its
/// tops towards the centre, as Flip puts it.
fn circle_reversed(r: f64) -> craft_geom::PathData {
    let mut bp = kurbo::Circle::new((0.0, 0.0), r).to_path(1e-3);
    bp = bp.reverse_subpaths();
    craft_geom::PathData::from_bezpath(&bp)
}

fn on(path: craft_geom::PathData, s: &str, style: CharStyle) -> TextLayout {
    let mut t = TextObject::point(Point::ZERO, s, style);
    t.kind = TextKind::OnPath { path, start: 0.25, end: None };
    layout(FontDb::global(), &t)
}

/// The largest gap between neighbouring bent letters of a word at the baseline and `h` above it,
/// where their bends put their edges; and how many glyphs were bent.
fn bent_gaps(l: &TextLayout, text: &str, path: &craft_geom::PathData, h: f64) -> (f64, f64, usize) {
    let ap = craft_geom::ArcPath::new(path);
    let at = |b: &GlyphBend, x: f64, y: f64| {
        let (p, d) = ap.at(b.s + x * b.step / b.advance);
        p + kurbo::Vec2::new(-d.y, d.x) * (y + b.rise)
    };
    let word = |byte: usize| text.get(..byte).map_or(0, |t| t.chars().filter(|c| c.is_whitespace()).count());
    // A mark, such as the dots of a letter, has no advance and bends with its letter.
    let letters = l.glyphs.iter().filter(|g| g.advance > 0.0);
    let bent: Vec<(&GlyphBend, usize)> = letters.filter_map(|g| g.bend.as_ref().map(|b| (b, g.byte))).collect();
    let (mut base, mut join) = (0.0f64, 0.0f64);
    for w in bent.windows(2) {
        let ((a, ab), (b, bb)) = (w[0], w[1]);
        if word(ab) != word(bb) {
            continue;
        }
        base = base.max((at(a, a.advance, 0.0) - at(b, 0.0, 0.0)).hypot());
        join = join.max((at(a, a.advance, -h) - at(b, 0.0, -h)).hypot());
    }
    (base, join, bent.len())
}

/// Joined Arabic on circles of three radii at three sizes, on both sides of the path: neighbouring
/// glyphs meet, at the baseline and at the height of the joining stroke.
#[test]
fn joined_glyphs_meet_on_a_curved_path() {
    let Some(face) = arabic_face() else {
        eprintln!("SKIPPED: joined_glyphs_meet_on_a_curved_path; no installed font covers Arabic");
        return;
    };
    eprintln!("ASSERTIONS RUN: joined_glyphs_meet_on_a_curved_path; Arabic font {} {}", face.family, face.style);
    let s = "سلسلة متصلة";
    for size in [12.0, 29.0, 72.0] {
        let style = CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size, ..CharStyle::default() };
        for r in [60.0, 110.0, 300.0] {
            for path in [circle(r), circle_reversed(r)] {
                let l = on(path.clone(), s, style.clone());
                let (base, join, n) = bent_gaps(&l, s, &path, size * 0.25);
                assert!(n >= 8, "the Arabic glyphs are bent ({n})");
                assert!(base <= 0.01 && join <= 0.01, "size {size} r {r}: baseline {base}, join {join}");
                for g in &l.glyphs {
                    let finite = g.outline.elements().iter().all(|e| e.end_point().is_none_or(|p| p.x.is_finite() && p.y.is_finite()));
                    assert!(finite, "a bent outline that isn't finite");
                }
            }
        }
    }
}

/// Latin type on the same path is placed as before: straight glyphs, not bent, each outline its
/// font's glyph through `xf`.
#[test]
fn latin_on_a_curved_path_stays_straight() {
    let db = FontDb::global();
    let style = CharStyle { size: 29.0, ..CharStyle::default() };
    let l = on(circle(110.0), "minimum", style);
    assert!(!l.glyphs.is_empty());
    for g in &l.glyphs {
        assert!(g.bend.is_none());
        let face = db.face_by_id(g.font_id).unwrap();
        let straight = g.xf * (*db.outline(&face, g.gid)).clone();
        assert_eq!(g.outline, straight, "glyph {} drawn through its xf", g.gid);
    }
}

/// On a straight path nothing turns: joined type is laid out exactly as before, straight.
#[test]
fn joined_type_on_a_straight_path_is_unchanged() {
    let Some(face) = arabic_face() else {
        eprintln!("SKIPPED: joined_type_on_a_straight_path_is_unchanged; no installed font covers Arabic");
        return;
    };
    let db = FontDb::global();
    let mut line = BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((400.0, 0.0));
    let style = CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size: 29.0, ..CharStyle::default() };
    let l = on(craft_geom::PathData::from_bezpath(&line), "سلسلة متصلة", style);
    for g in &l.glyphs {
        assert!(g.bend.is_none());
        let face = db.face_by_id(g.font_id).unwrap();
        assert_eq!(g.outline, g.xf * (*db.outline(&face, g.gid)).clone());
    }
}
