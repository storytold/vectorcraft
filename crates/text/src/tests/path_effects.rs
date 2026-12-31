//! Type on a path's effects with Latin, Arabic and mixed text. Arabic gets the glyphs point type
//! gets (joined forms, ligatures) in the same visual order along the path, on a circle and on a
//! reversed path too; every effect keeps each glyph's size. Arabic fonts are installed ones (none is
//! kept in the repository): without one the Arabic tests say so and stop. The tests of where joined
//! letters meet and where their caret stands use a font built here ([`block_letters`]).
use crate::*;
use kurbo::{ParamCurveNearest, Point, Shape};
use std::sync::Arc;
use vectorcraft_doc::{CharStyle, ParaDirection, PathAlign, PathEffect, TextKind};

const TEXT: &str = "سكة للتصميم";

fn arabic_face() -> Option<Arc<FontFace>> {
    let db = FontDb::global();
    ["Noto Sans Arabic", "Geeza Pro", "Arial"]
        .into_iter()
        .filter_map(|name| db.face(name, "Regular"))
        .find(|f| TEXT.chars().filter(|c| !c.is_whitespace()).all(|c| f.covers(c)))
}

fn style(face: &FontFace) -> CharStyle {
    CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size: 24.0, ..CharStyle::default() }
}

/// `TEXT` set right to left as point type, or on `kind`.
fn set(face: &FontFace, kind: Option<TextKind>) -> TextLayout {
    let mut t = TextObject::point(Point::ZERO, TEXT, style(face));
    t.para.direction = Some(ParaDirection::RightToLeft);
    if let Some(kind) = kind {
        t.kind = kind;
    }
    layout(FontDb::global(), &t)
}

/// A straight path from (0, 0) to (`len`, 0), or the reverse.
fn line(len: f64, reversed: bool) -> craft_geom::PathData {
    let (a, b) = if reversed { (Point::new(len, 0.0), Point::ZERO) } else { (Point::ZERO, Point::new(len, 0.0)) };
    craft_geom::PathData::from_bezpath(&kurbo::Line::new(a, b).to_path(1e-3))
}

fn circle(r: f64) -> craft_geom::PathData {
    craft_geom::PathData::from_bezpath(&kurbo::Circle::new((0.0, 0.0), r).to_path(1e-3))
}

/// The glyphs drawn (not spaces), as (glyph id, byte), in the order they are laid out.
fn glyphs(l: &TextLayout) -> Vec<(u32, usize)> {
    l.glyphs.iter().filter(|g| TEXT.get(g.byte..g.byte + g.len).is_some_and(|c| !c.trim().is_empty())).map(|g| (g.gid, g.byte)).collect()
}

/// The point type's glyphs, left to right on the page.
fn point_glyphs(face: &FontFace) -> Vec<(u32, usize)> {
    let l = set(face, None);
    let mut g: Vec<_> = l
        .glyphs
        .iter()
        .filter(|g| TEXT.get(g.byte..g.byte + g.len).is_some_and(|c| !c.trim().is_empty()))
        .map(|g| (g.origin.x, g.gid, g.byte))
        .collect();
    g.sort_by(|a, b| a.0.total_cmp(&b.0));
    g.into_iter().map(|(_, gid, byte)| (gid, byte)).collect()
}

#[test]
fn arabic_on_a_line_has_the_point_types_shaped_glyphs_in_its_order() {
    let Some(face) = arabic_face() else {
        eprintln!("no Arabic font installed: skipped");
        return;
    };
    let point = point_glyphs(&face);
    assert!(point.len() >= 6, "{point:?}");
    let l = set(&face, Some(TextKind::OnPath { path: line(600.0, false), start: 0.0, end: None }));
    // Along the path (left to right here): the same glyphs as point type left to right.
    let mut along: Vec<_> = l
        .glyphs
        .iter()
        .filter(|g| TEXT.get(g.byte..g.byte + g.len).is_some_and(|c| !c.trim().is_empty()))
        .map(|g| (g.origin.x, g.gid, g.byte))
        .collect();
    along.sort_by(|a, b| a.0.total_cmp(&b.0));
    let along: Vec<_> = along.into_iter().map(|(_, gid, byte)| (gid, byte)).collect();
    assert_eq!(along, point, "glyph ids and clusters along the path");
    assert_eq!(glyphs(&l).len(), point.len());
}

#[test]
fn arabic_on_a_circle_and_flipped_keeps_its_shaped_glyphs() {
    let Some(face) = arabic_face() else {
        eprintln!("no Arabic font installed: skipped");
        return;
    };
    let mut point = point_glyphs(&face);
    point.sort();
    for kind in
        [TextKind::OnPath { path: circle(150.0), start: 0.25, end: None }, TextKind::OnPath { path: line(600.0, true), start: 0.0, end: None }]
    {
        let l = set(&face, Some(kind.clone()));
        let mut got = glyphs(&l);
        got.sort();
        assert_eq!(got, point, "the same shaped glyphs: {kind:?}");
        assert!(!l.overflow);
        let b = l.bounds;
        assert!(b.width() > 0.0 && b.height() > 0.0);
    }
}

/// The open curve and the circle the effects are tried on.
fn paths() -> [craft_geom::PathData; 2] {
    let mut curve = kurbo::BezPath::new();
    curve.move_to((80.0, 160.0));
    curve.curve_to((300.0, 60.0), (500.0, 260.0), (820.0, 140.0));
    [craft_geom::PathData::from_bezpath(&curve), circle(150.0)]
}

/// `text` in `style` set as point type, and on `path` with `effect`, aligned as new type is (to the
/// start of its paragraph's direction).
fn point_and_on_path(text: &str, style: CharStyle, path: &craft_geom::PathData, effect: PathEffect) -> (TextLayout, TextLayout) {
    let mut t = TextObject::point(Point::ZERO, text, style);
    t.para.justify = vectorcraft_doc::Justify::Auto;
    t.para.direction = text.chars().any(|c| ('\u{600}'..='\u{6ff}').contains(&c)).then_some(ParaDirection::RightToLeft);
    let point = layout(FontDb::global(), &t);
    t.kind = TextKind::OnPath { path: path.clone(), start: 0.05, end: None };
    t.path_effect = effect;
    (point, layout(FontDb::global(), &t))
}

/// The texts tried: Latin, Arabic and mixed (the Arabic ones only with an Arabic font installed).
fn texts() -> Vec<(&'static str, CharStyle)> {
    let latin = CharStyle { size: 24.0, ..CharStyle::default() };
    let mut out = vec![("Gravity sample", latin)];
    if let Some(face) = arabic_face() {
        out.push((TEXT, style(&face)));
        out.push(("سكة للتصميم gravity", style(&face)));
    } else {
        eprintln!("no Arabic font installed: Latin only");
    }
    out
}

/// The drawn glyphs of `on` (type on a path) in blocks that each move as one, laid out as `point`
/// (the same type as point type) lays them out: each glyph with its point-type twin, and the map
/// from point-type text space to the block's place on the path. A block is a run of glyphs placed
/// by one transform; checking that each glyph is that transform of its twin checks that a joined
/// word keeps its point-type shape (joins and any offsets the font sets between joined letters)
/// whatever the font.
fn blocks<'a>(text: &str, point: &'a TextLayout, on: &'a TextLayout) -> Vec<(kurbo::Affine, Vec<(&'a PositionedGlyph, &'a PositionedGlyph)>)> {
    let drawn = on.glyphs.iter().filter(|g| text.get(g.byte..g.byte + g.len).is_some_and(|c| !c.trim().is_empty()));
    let mut out: Vec<(kurbo::Affine, Vec<(&PositionedGlyph, &PositionedGlyph)>)> = vec![];
    for g in drawn {
        let Some(twin) = point.glyphs.iter().find(|p| p.byte == g.byte && p.gid == g.gid) else { continue };
        let xf = g.xf * twin.xf.inverse();
        let same = |a: kurbo::Affine| a.as_coeffs().iter().zip(xf.as_coeffs()).all(|(x, y)| (x - y).abs() < 1e-6);
        match out.last_mut() {
            Some((block, members)) if same(*block) => members.push((g, twin)),
            _ => out.push((xf, vec![(g, twin)])),
        }
    }
    out
}

/// The middle of a block's baseline on the path: the middle of its glyphs' point-type baseline,
/// mapped by the block's transform.
fn baseline_middle(block: &(kurbo::Affine, Vec<(&PositionedGlyph, &PositionedGlyph)>)) -> Point {
    let (xf, members) = block;
    let left = members.iter().map(|(_, p)| (p.xf * Point::ZERO).x).fold(f64::INFINITY, f64::min);
    let right = members
        .iter()
        .map(|(_, p)| {
            let [a, b, ..] = p.xf.as_coeffs();
            (p.xf * Point::new(p.advance / a.hypot(b), 0.0)).x
        })
        .fold(f64::NEG_INFINITY, f64::max);
    *xf * Point::new((left + right) / 2.0, 0.0)
}

/// How far `p` is from `path`.
fn off_path(path: &craft_geom::PathData, p: Point) -> f64 {
    path.to_bezpath().segments().map(|s| kurbo::ParamCurveNearest::nearest(&s, p, 1e-4).distance_sq).fold(f64::INFINITY, f64::min).sqrt()
}

/// The words of `text` (by the spaces before a byte).
fn word(text: &str, b: usize) -> usize {
    text.get(..b).map_or(0, |t| t.chars().filter(|c| c.is_whitespace()).count())
}

/// Gravity: the middle of each glyph's baseline lies on the path and its vertical edges point at the
/// path's centre, for Latin, Arabic and mixed text on an open curve and a circle. For a joined letter
/// that is the straight glyph it is bent from.
#[test]
fn gravity_points_vertical_edges_at_the_path_centre() {
    for path in paths() {
        let centre = path.bounds().unwrap_or_default().center();
        for (text, style) in texts() {
            let (point, l) = point_and_on_path(text, style, &path, PathEffect::Gravity);
            assert!(!l.overflow, "{text}");
            let bs = blocks(text, &point, &l);
            assert!(!bs.is_empty(), "{text}: nothing drawn");
            // A mark without an advance has no baseline.
            for b in bs.iter().filter(|b| b.1.iter().any(|(g, _)| g.advance > 1e-9)) {
                let mid = baseline_middle(b);
                assert!(off_path(&path, mid) < 0.05, "{text}: a baseline middle {} pt off the path", off_path(&path, mid));
                let [_, _, c, d, ..] = b.0.as_coeffs();
                let up = -kurbo::Vec2::new(c, d).normalize();
                let out = (mid - centre).normalize();
                assert!(
                    up.dot(out).abs() > 1.0 - 1e-6,
                    "{text}: vertical edges at {}° to the centre",
                    up.dot(out).clamp(-1.0, 1.0).acos().to_degrees()
                );
            }
        }
    }
}

/// Stair Step: a joined Arabic word steps as one block, keeping its point-type shape, so its joins
/// stay closed; Latin glyphs each step on their own; the two Arabic words step apart.
#[test]
fn stair_step_keeps_joined_words_on_one_baseline() {
    let [curve, _] = paths();
    let latin = "Stairs";
    let (point, l) = point_and_on_path(latin, CharStyle { size: 24.0, ..CharStyle::default() }, &curve, PathEffect::StairStep);
    assert_eq!(blocks(latin, &point, &l).len(), latin.len(), "Latin steps glyph by glyph");
    let Some(face) = arabic_face() else {
        eprintln!("no Arabic font installed: skipped");
        return;
    };
    let (point, l) = point_and_on_path(TEXT, style(&face), &curve, PathEffect::StairStep);
    let bs = blocks(TEXT, &point, &l);
    assert_eq!(bs.len(), 2, "one block a word");
    for b in &bs {
        assert!(b.1.len() > 1);
        assert!(b.1.iter().all(|(g, _)| word(TEXT, g.byte) == word(TEXT, b.1[0].0.byte)), "a block is one word");
    }
    assert!((baseline_middle(&bs[0]).y - baseline_middle(&bs[1]).y).abs() > 0.5, "the two words step apart");
}

/// Stair Step: the middle of a joined Arabic word's baseline lies on the path, on an open curve and
/// a circle, alone or beside Latin.
#[test]
fn stair_step_sets_joined_words_on_the_path_by_their_middle() {
    let Some(face) = arabic_face() else {
        eprintln!("no Arabic font installed: skipped");
        return;
    };
    for path in paths() {
        for text in [TEXT, "سكة للتصميم gravity"] {
            let (point, l) = point_and_on_path(text, style(&face), &path, PathEffect::StairStep);
            for b in blocks(text, &point, &l).iter().filter(|b| b.1.len() > 1) {
                let off = off_path(&path, baseline_middle(b));
                assert!(off < 0.05, "{text}: the middle of a word's baseline is {off} pt off the path");
            }
        }
    }
}

/// 3D Ribbon: every glyph keeps its width (horizontal edges stay horizontal, vertical edges stand
/// across the path); a Latin glyph sits with the middle of its baseline on the path, and a joined
/// Arabic word stands level on one baseline centred on the path, so its joins meet.
#[test]
fn ribbon_sets_every_glyph_on_the_path_at_its_size() {
    for path in paths() {
        let along = path.to_bezpath();
        for (text, style) in texts() {
            let (point, l) = point_and_on_path(text, style, &path, PathEffect::Ribbon3d);
            for g in l.glyphs.iter().filter(|g| text.get(g.byte..g.byte + g.len).is_some_and(|c| !c.trim().is_empty())) {
                let Some(p) = point.glyphs.iter().find(|p| p.byte == g.byte && p.gid == g.gid) else { continue };
                let [a, b, ..] = g.xf.as_coeffs();
                let [pa, pb, ..] = p.xf.as_coeffs();
                assert!(
                    (a.hypot(b) / pa.hypot(pb) - 1.0).abs() < 1e-6,
                    "{text}: the glyph at byte {} is {} as wide",
                    g.byte,
                    a.hypot(b) / pa.hypot(pb)
                );
                // The middle of its baseline, in font units: half its advance.
                let mid = g.xf * Point::new(g.advance / 2.0 / pa.hypot(pb), 0.0);
                if !g.rtl {
                    let off =
                        along.segments().map(|s| kurbo::ParamCurveNearest::nearest(&s, mid, 1e-4).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
                    assert!(off < 0.05, "{text}: the glyph at byte {} stands {off} pt off the path", g.byte);
                }
            }
        }
    }
}

/// 3D Ribbon: a joined Arabic word is placed as one unit, keeping its point-type shape (so its
/// joins meet), with the middle of its baseline on the path, on an open curve and on a circle.
#[test]
fn ribbon_keeps_joined_words_on_one_baseline() {
    let Some(face) = arabic_face() else {
        eprintln!("no Arabic font installed: skipped");
        return;
    };
    for curve in paths() {
        let (point, l) = point_and_on_path(TEXT, style(&face), &curve, PathEffect::Ribbon3d);
        let bs = blocks(TEXT, &point, &l);
        assert_eq!(bs.len(), 2, "one unit a word");
        for b in &bs {
            assert!(!b.1.is_empty(), "a unit holds the glyphs of its word");
            assert!(b.1.iter().all(|(g, _)| word(TEXT, g.byte) == word(TEXT, b.1[0].0.byte)), "a unit is one word");
            let off = off_path(&curve, baseline_middle(b));
            assert!(off < 0.05, "the middle of a word's baseline is {off} pt off the path");
        }
    }
}

/// Skew bends joined Arabic glyphs along a curved path, as Rainbow does, so where one ends along the
/// path the next begins and their joins meet; Latin glyphs stay unbent.
#[test]
fn skew_bends_joined_glyphs_so_their_joins_meet() {
    let [_, circle] = paths();
    let (_, latin) = point_and_on_path("Skewed", CharStyle { size: 24.0, ..CharStyle::default() }, &circle, PathEffect::Skew);
    assert!(!latin.glyphs.is_empty(), "the Latin text is laid out");
    assert!(latin.glyphs.iter().all(|g| g.bend.is_none()));
    let Some(face) = arabic_face() else {
        eprintln!("no Arabic font installed: skipped");
        return;
    };
    let (_, l) = point_and_on_path(TEXT, CharStyle { size: 48.0, ..style(&face) }, &circle, PathEffect::Skew);
    // A mark, such as the dots of a letter, has no advance and bends with its letter.
    let letters = l.glyphs.iter().filter(|g| g.advance > 0.0);
    let bent: Vec<_> = letters.filter_map(|g| g.bend.map(|b| (g.byte, b))).collect();
    assert!(bent.len() >= 6, "{bent:?}");
    let word = |b: usize| TEXT.get(..b).map_or(0, |t| t.chars().filter(|c| c.is_whitespace()).count());
    for w in bent.windows(2).filter(|w| word(w[0].0) == word(w[1].0)) {
        let (a, b) = (w[0].1, w[1].1);
        assert!((a.s + a.step - b.s).abs() < 1e-6, "a gap along the path between joined glyphs: {a:?} {b:?}");
    }
}

/// The farthest that a point at the end of a segment of `a` lies from the curves of `b`.
fn farthest(a: &kurbo::BezPath, b: &kurbo::BezPath) -> f64 {
    let off = |p: Point| b.segments().map(|s| s.nearest(p, 1e-6).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
    a.elements().iter().filter_map(|el| el.end_point()).map(off).fold(0.0, f64::max)
}

/// On a circle, whose center every line across it runs through, Gravity draws type as Rainbow does,
/// joined and unjoined, run either way (<https://helpx.adobe.com/illustrator/using/creating-type-path.html>).
#[test]
fn gravity_is_rainbow_on_a_circle() {
    let db = block_letters();
    for r in [60.0, 150.0] {
        let back = craft_geom::PathData::from_bezpath(&circle(r).to_bezpath().reverse_subpaths());
        for path in [circle(r), back] {
            let joined = |effect| layout(&db, &blocks_on_path("سلم سلم", &path, 0.1, effect));
            let mut pairs = vec![("block letters", joined(PathEffect::Gravity), joined(PathEffect::Rainbow))];
            for (text, style) in texts() {
                let set = |effect| point_and_on_path(text, style.clone(), &path, effect).1;
                pairs.push((text, set(PathEffect::Gravity), set(PathEffect::Rainbow)));
            }
            for (text, gravity, rainbow) in &pairs {
                let mut drawn = 0;
                assert_eq!(gravity.glyphs.len(), rainbow.glyphs.len(), "{text}");
                for (g, h) in gravity.glyphs.iter().zip(&rainbow.glyphs) {
                    assert_eq!(g.bend.is_some(), h.bend.is_some(), "{text}: byte {}", g.byte);
                    assert!(g.origin.distance(h.origin) < 0.05 && (g.angle - h.angle).abs() < 1e-6, "{text}: the caret at byte {}", g.byte);
                    if g.outline.elements().is_empty() {
                        continue;
                    }
                    let off = farthest(&g.outline, &h.outline).max(farthest(&h.outline, &g.outline));
                    assert!(off < 0.05, "{text}, radius {r}: the glyph at byte {} is {off} pt off", g.byte);
                    drawn += 1;
                }
                assert!(drawn >= 6, "{text}: {drawn} glyphs drawn");
            }
            assert_eq!(pairs[0].1.glyphs.iter().filter(|g| g.bend.is_some()).count(), 6, "each joined letter bends");
        }
    }
}

/// Along a straight side of a rectangle the path does not turn, but the line from the center does:
/// Gravity bends joined letters there too, and they meet.
#[test]
fn gravity_bends_joined_letters_along_a_straight_side() {
    let path = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 200.0, 120.0));
    let l = layout(&block_letters(), &blocks_on_path("سلمسلم", &path, 0.05, PathEffect::Gravity));
    assert_eq!(l.glyphs.len(), 6);
    for g in &l.glyphs {
        assert_eq!(g.bend.map(|b| b.edges), Some(BendEdges::Center(Point::new(100.0, 60.0))), "byte {}", g.byte);
    }
    for w in l.glyphs.windows(2) {
        let edge = common_edge(&w[0].outline, &w[1].outline);
        assert!(edge > BLOCK * 0.5 - 0.1, "bytes {} and {} have {edge} pt of an edge in common", w[0].byte, w[1].byte);
    }
}

/// Gravity stays finite where the line from the path's centre runs along the path: on a nearly flat
/// path, an S-curve and a straight line (whose centre lies on it), every glyph's transform is
/// finite and invertible and every glyph lies within a few type sizes of the path's bounds.
#[test]
fn gravity_stays_finite_on_flat_and_s_shaped_paths() {
    let curve = |els: &[(f64, f64)]| {
        let mut b = kurbo::BezPath::new();
        b.move_to(els[0]);
        b.curve_to(els[1], els[2], els[3]);
        craft_geom::PathData::from_bezpath(&b)
    };
    let paths = [
        ("nearly flat", curve(&[(0.0, 0.0), (300.0, 0.5), (600.0, -0.5), (900.0, 0.0)])),
        ("S-curve", curve(&[(0.0, 100.0), (300.0, -200.0), (600.0, 400.0), (900.0, 100.0)])),
        ("straight", curve(&[(0.0, 0.0), (300.0, 0.0), (600.0, 0.0), (900.0, 0.0)])),
    ];
    let db = block_letters();
    for (name, path) in &paths {
        let b = path.bounds().unwrap_or_default().inflate(24.0 * 4.0, 24.0 * 4.0);
        // Joined letters over the middle of the path, where it passes through its center.
        let joined = ("سلم سلم", layout(&db, &blocks_on_path("سلم سلم", path, 0.47, PathEffect::Gravity)));
        assert_eq!(joined.1.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).count(), 6, "{name}");
        let set = texts().into_iter().map(|(text, style)| (text, point_and_on_path(text, style, path, PathEffect::Gravity).1));
        for (text, l) in set.chain([joined]) {
            assert!(l.bounds.x0.is_finite() && l.bounds.y1.is_finite(), "{name} {text}: {:?}", l.bounds);
            for g in &l.glyphs {
                assert!(g.xf.is_finite() && g.xf.determinant().abs() > 0.0, "{name} {text}: {:?}", g.xf);
                if g.outline.elements().is_empty() {
                    continue;
                }
                let gb = g.outline.bounding_box();
                assert!(b.contains(gb.origin()) && b.contains(Point::new(gb.x1, gb.y1)), "{name} {text}: a glyph at {gb:?}, the path within {b:?}");
            }
        }
    }
}

/// On a straight path, whose center lies on it, Gravity has no line to lean type along: the type
/// stands as Rainbow sets it instead of lying flat.
#[test]
fn gravity_stands_type_up_on_a_straight_path() {
    let slanted = craft_geom::PathData::from_bezpath(&kurbo::Line::new((0.0, 0.0), (400.0, 300.0)).to_path(1e-3));
    for path in [line(600.0, false), line(600.0, true), slanted] {
        let outlines = |effect: PathEffect| {
            let (_, l) = point_and_on_path("Level", CharStyle { size: 24.0, ..CharStyle::default() }, &path, effect);
            l.glyphs.iter().map(|g| g.outline.clone()).collect::<Vec<_>>()
        };
        let gravity = outlines(PathEffect::Gravity);
        assert_eq!(gravity.len(), "Level".len());
        assert_eq!(gravity, outlines(PathEffect::Rainbow));
    }
}

/// The width of a letter of [`block_letters`] at 24 pt.
const BLOCK: f64 = 12.0;

/// A font whose Arabic letters are blocks as wide as their advance (half an em) and a quarter of an
/// em tall, standing on the baseline: the edges of two letters side by side fall together.
fn block_letters() -> FontDb {
    block_letters_with(500.0, 0.0)
}

/// Block letters with ink `width` wide and an accent the font gives the advance `mark_advance`, in
/// font units.
fn block_letters_with(width: f64, mark_advance: f64) -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    let block = kurbo::Rect::new(0.0, 0.0, width, 250.0).to_path(0.1);
    let mut glyphs: Vec<FileGlyph> = ['س', 'ل', 'م', 'ᠠ'].map(|ch| FileGlyph { ch, outline: block.clone(), advance: 500.0 }).into();
    glyphs.push(FileGlyph { ch: ' ', outline: kurbo::BezPath::new(), advance: 250.0 });
    // The acute accent follows the left-to-right Mongolian letter at the end of its advance.
    let mark = kurbo::Rect::new(-375.0, 300.0, -250.0, 400.0).to_path(0.1);
    glyphs.push(FileGlyph { ch: '\u{0301}', outline: mark, advance: mark_advance });
    let info = FileFontInfo { family: "Block Letters".into(), style: "Regular".into(), ascent: 800.0, descent: -200.0, ..Default::default() };
    let Some(font) = build_file_font(&info, &glyphs) else { panic!("the test font builds") };
    assert_eq!(db.add_font(font), 1);
    db
}

/// `text` in [`block_letters`] at 24 pt on `path` from `start`, with `effect`.
fn blocks_on_path(text: &str, path: &craft_geom::PathData, start: f64, effect: PathEffect) -> TextObject {
    let style = CharStyle { font_family: "Block Letters".into(), font_style: "Regular".into(), size: 24.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::ZERO, text, style);
    t.kind = TextKind::OnPath { path: path.clone(), start, end: None };
    t.path_effect = effect;
    t
}

/// How long the edge is that two outlines have in common: the farthest apart that two points of
/// `a` are which are also points of `b`.
fn common_edge(a: &kurbo::BezPath, b: &kurbo::BezPath) -> f64 {
    let points = |p: &kurbo::BezPath| p.elements().iter().filter_map(|el| el.end_point()).collect::<Vec<_>>();
    let of_b = points(b);
    let common: Vec<Point> = points(a).into_iter().filter(|p| of_b.iter().any(|q| p.distance(*q) < 0.02)).collect();
    common.iter().flat_map(|p| common.iter().map(|q| p.distance(*q))).fold(0.0, f64::max)
}

/// An ellipse, an arc, and a wave that passes near its center under the text of
/// [`joined_letters_meet_with_every_effect`].
fn round_paths() -> [craft_geom::PathData; 3] {
    let mut arc = kurbo::BezPath::new();
    arc.move_to((0.0, 90.0));
    arc.curve_to((60.0, 0.0), (200.0, 0.0), (260.0, 90.0));
    let mut wave = kurbo::BezPath::new();
    wave.move_to((0.0, 60.0));
    wave.curve_to((90.0, -60.0), (150.0, 180.0), (260.0, 50.0));
    let ellipse = kurbo::Ellipse::new((130.0, 90.0), (125.0, 45.0), 0.0).to_path(1e-3);
    [ellipse, arc, wave].map(|p| craft_geom::PathData::from_bezpath(&p))
}

/// With every effect, on a curve, a circle, an ellipse, an arc and a wave run either way, a joined
/// letter meets the next one of its word along the whole height of their edges.
#[test]
fn joined_letters_meet_with_every_effect() {
    let (db, text) = (block_letters(), "سلم سلم");
    for path in paths().into_iter().chain(round_paths()) {
        let back = craft_geom::PathData::from_bezpath(&path.to_bezpath().reverse_subpaths());
        for path in [path, back] {
            for effect in PathEffect::ALL {
                let l = layout(&db, &blocks_on_path(text, &path, 0.25, effect));
                assert!(!l.overflow, "{effect:?}");
                let mut met = 0;
                for w in l.glyphs.windows(2) {
                    let [a, b] = w else { continue };
                    if a.outline.elements().is_empty() || b.outline.elements().is_empty() {
                        continue;
                    }
                    let edge = common_edge(&a.outline, &b.outline);
                    assert!(edge > BLOCK * 0.5 - 0.1, "{effect:?}: bytes {} and {} have {edge} pt of an edge in common", a.byte, b.byte);
                    met += 1;
                }
                assert_eq!(met, 4, "{effect:?}: two words of three letters");
            }
        }
    }
}

#[test]
fn stair_step_splits_joined_words_at_a_zero_width_space() {
    let db = block_letters();
    let slope = craft_geom::PathData::from_bezpath(&kurbo::Line::new((0.0, 0.0), (300.0, 300.0)).to_path(1e-3));
    let mut t = blocks_on_path("سلم\u{200b}سلم", &slope, 0.0, PathEffect::StairStep);
    t.para.justify = vectorcraft_doc::Justify::Left;
    let l = layout(&db, &t);
    let levels: Vec<_> = l.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| g.origin.y).collect();
    let first = 1.5 * BLOCK * std::f64::consts::FRAC_1_SQRT_2;
    let second = 4.5 * BLOCK * std::f64::consts::FRAC_1_SQRT_2;
    assert_eq!(levels.len(), 6);
    for (actual, expected) in levels.into_iter().zip([first, first, first, second, second, second]) {
        assert!((actual - expected).abs() < 1e-6, "expected {expected}, got {actual}");
    }
}

/// The caret before a joined letter stands on the baseline the letter is drawn on, with every effect
/// that places a word as one block and every Align to Path setting.
#[test]
fn the_caret_of_joined_letters_stands_on_their_drawn_baseline() {
    let (db, text) = (block_letters(), "سلم سلم");
    for path in paths() {
        for effect in [PathEffect::Ribbon3d, PathEffect::StairStep] {
            for align in PathAlign::ALL {
                let mut t = blocks_on_path(text, &path, 0.25, effect);
                t.path_align = align;
                let l = layout(&db, &t);
                let letters: Vec<&PositionedGlyph> = l.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).collect();
                assert_eq!(letters.len(), 6);
                for g in letters {
                    // The letter's right end, where the caret before a right-to-left letter stands.
                    let drawn = g.xf * Point::new(f64::from(FILE_FONT_UPEM) * 0.5, 0.0);
                    let (top, bottom) = caret_position(&l, g.byte);
                    let off = kurbo::Line::new(top, bottom).nearest(drawn, 1e-9).distance_sq.sqrt();
                    assert!(off < 1e-6, "{effect:?} {align:?}: the caret at byte {} is {off} pt off the letter's end", g.byte);
                }
            }
        }
    }
}

/// Under Gravity the caret's baseline touches the bent baseline of a joined letter at its middle, with
/// every Align to Path setting, and the caret before the letter stands at the end of that baseline. The
/// letters on the S-curve are over the middle of the path, where it passes through its center.
#[test]
fn the_caret_under_gravity_stands_on_the_bent_baseline() {
    let (db, text) = (block_letters(), "سلم سلم");
    let mut s_curve = kurbo::BezPath::new();
    s_curve.move_to((0.0, 100.0));
    s_curve.curve_to((300.0, -200.0), (600.0, 400.0), (900.0, 100.0));
    let s_curve = craft_geom::PathData::from_bezpath(&s_curve);
    for (path, start) in paths().into_iter().map(|path| (path, 0.35)).chain([(s_curve, 0.47)]) {
        for align in PathAlign::ALL {
            let mut t = blocks_on_path(text, &path, start, PathEffect::Gravity);
            t.path_align = align;
            let l = layout(&db, &t);
            let letters: Vec<&PositionedGlyph> = l.glyphs.iter().filter(|g| g.bend.is_some()).collect();
            assert_eq!(letters.len(), 6);
            for g in letters {
                let along = kurbo::Vec2::from_angle(g.angle) * g.advance;
                let middle = g.origin + along * 0.5;
                // The baseline is the lower edge of the block.
                let off = g.outline.segments().map(|s| s.nearest(middle, 1e-6).distance_sq).fold(f64::INFINITY, f64::min).sqrt();
                assert!(off < 0.05, "{align:?}: the caret's baseline is {off} pt off the letter at byte {}", g.byte);
                let (top, bottom) = caret_position(&l, g.byte);
                let off = kurbo::Line::new(top, bottom).nearest(g.origin + along, 1e-9).distance_sq.sqrt();
                assert!(off < 1e-6, "{align:?}: the caret at byte {} is {off} pt off the end of its baseline", g.byte);
            }
        }
    }
}

/// A word that starts before an open path's start: the letters drawn stand where they do alone, as
/// the ones that are not drawn are in no block with them.
#[test]
fn letters_before_the_path_do_not_move_the_ones_drawn() {
    let (db, path) = (block_letters(), line(600.0, false));
    for effect in [PathEffect::Ribbon3d, PathEffect::StairStep, PathEffect::Gravity] {
        // The word's six letters start 60 pt before the path, so only the last along it is drawn.
        let l = layout(&db, &blocks_on_path("سلمسلم", &path, -0.1, effect));
        let drawn: Vec<Point> = l.glyphs.iter().filter(|g| !g.off_path).map(|g| g.xf * Point::ZERO).collect();
        assert_eq!(drawn.len(), 1, "{effect:?}: {drawn:?}");
        assert!(drawn[0].to_vec2().hypot() < 1e-6, "{effect:?}: {drawn:?}");
    }
}

/// A paragraph break, which no glyph stands for on a path, ends a word: Stair Step puts the words
/// before and after it on levels of their own.
#[test]
fn a_paragraph_break_ends_a_joined_word() {
    let (db, slope) = (block_letters(), craft_geom::PathData::from_bezpath(&kurbo::Line::new((0.0, 0.0), (300.0, 300.0)).to_path(1e-3)));
    let l = layout(&db, &blocks_on_path("سلم\nسلم", &slope, 0.25, PathEffect::StairStep));
    let mut levels: Vec<f64> = l.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| g.origin.y).collect();
    assert_eq!(levels.len(), 6);
    levels.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    assert_eq!(levels.len(), 2, "{levels:?}");
}

/// Where a word runs from one subpath onto the next, its letters stay on the subpath each is set on:
/// 3D Ribbon and Stair Step place the parts apart, and Rainbow, Skew and Gravity don't bend the letter
/// over the gap.
#[test]
fn a_joined_word_over_two_subpaths_stays_on_them() {
    let db = block_letters();
    let quarter = |x: f64| kurbo::Arc::new((x, 0.0), (60.0, 60.0), std::f64::consts::PI, std::f64::consts::FRAC_PI_2, 0.0).to_path(1e-3);
    let mut two = quarter(0.0);
    two.extend(quarter(500.0));
    let path = craft_geom::PathData::from_bezpath(&two);
    // Three and a half letters on the first subpath, two and a half on the second.
    let first = 60.0 * std::f64::consts::FRAC_PI_2;
    let start = (first - 3.5 * BLOCK) / (2.0 * first);
    for effect in PathEffect::ALL {
        let l = layout(&db, &blocks_on_path("سلمسلم", &path, start, effect));
        assert_eq!(l.glyphs.len(), 6, "{effect:?}");
        for g in &l.glyphs {
            let ink = g.outline.bounding_box();
            let on = |x: f64| ink.x0 > x - 100.0 && ink.x1 < x + 60.0;
            assert!(on(0.0) || on(500.0), "{effect:?}: the letter at byte {} is drawn at {ink:?}", g.byte);
        }
        let second = l.glyphs.iter().filter(|g| g.outline.bounding_box().x0 > 250.0).count();
        assert!((2..=3).contains(&second), "{effect:?}: {second} letters on the second subpath");
    }
}

/// Ink beyond the end of a subpath stays at its end when the letter's advance fits on it.
#[test]
fn bent_ink_that_overhangs_a_subpath_stays_on_it() {
    let db = block_letters_with(1000.0, 0.0);
    let mut two = kurbo::BezPath::new();
    two.move_to((0.0, 0.0));
    two.quad_to((60.0, 0.0), (60.0, 60.0));
    let first = craft_geom::ArcPath::new(&craft_geom::PathData::from_bezpath(&two));
    two.move_to((500.0, 0.0));
    two.line_to((600.0, 0.0));
    let path = craft_geom::PathData::from_bezpath(&two);
    let start = (first.len() - 1.5 * BLOCK) / craft_geom::ArcPath::new(&path).len();
    let end = first.at(first.len()).0;
    for effect in [PathEffect::Rainbow, PathEffect::Skew, PathEffect::Gravity] {
        let mut t = blocks_on_path("س", &path, start, effect);
        t.para.justify = vectorcraft_doc::Justify::Left;
        let l = layout(&db, &t);
        assert_eq!(l.glyphs.len(), 1, "{effect:?}");
        let g = &l.glyphs[0];
        let bend = g.bend.expect("the letter bends on the first subpath");
        assert!((bend.s + bend.step * 1.5 - first.len()).abs() < 1e-6, "{effect:?}: {bend:?}");
        let ink = g.outline.bounding_box();
        assert!(ink.x1 < 70.0, "{effect:?}: ink reaches across the gap: {ink:?}");
        let distance = g.outline.elements().iter().filter_map(|el| el.end_point()).map(|p| p.distance(end)).fold(f64::INFINITY, f64::min);
        assert!(distance < 0.01, "{effect:?}: ink misses the end by {distance} pt");
    }
}

/// A mark whose pen is at a seam uses its letter's subpath.
#[test]
fn a_mark_at_a_seam_stays_with_its_letter() {
    let db = block_letters();
    let mut two = kurbo::BezPath::new();
    two.move_to((0.0, 0.0));
    two.quad_to((60.0, 0.0), (60.0, 60.0));
    let seam = craft_geom::ArcPath::new(&craft_geom::PathData::from_bezpath(&two)).len();
    two.move_to((500.0, 0.0));
    two.quad_to((560.0, 0.0), (560.0, 60.0));
    let path = craft_geom::PathData::from_bezpath(&two);
    let length = craft_geom::ArcPath::new(&path).len();
    for effect in [PathEffect::Rainbow, PathEffect::Skew, PathEffect::Gravity] {
        let start = (seam - BLOCK) / length;
        let l = layout(&db, &blocks_on_path("ᠠ\u{0301}", &path, start, effect));
        let [letter, mark] = l.glyphs.as_slice() else { panic!("{effect:?}: expected a letter and a mark") };
        assert_eq!(letter.byte, mark.byte);
        assert_eq!(mark.advance, 0.0);
        let a = letter.bend.expect("the letter bends up to the seam");
        let b = mark.bend.expect("the mark bends on the letter's subpath");
        assert!((a.s + a.step - seam).abs() < 1e-6 && (b.s - seam).abs() < 1e-6, "{effect:?}: {a:?} {b:?}");
        let ink = mark.outline.bounding_box();
        assert!(ink.x0 > 40.0 && ink.x1 < 80.0, "{effect:?}: {ink:?}");

        let start = (seam - BLOCK * 0.5) / length;
        let l = layout(&db, &blocks_on_path("ᠠ\u{0301}", &path, start, effect));
        let [letter, mark] = l.glyphs.as_slice() else { panic!("{effect:?}: expected a letter and a mark") };
        assert!(letter.bend.is_none() && mark.bend.is_none(), "{effect:?}: the letter crosses the seam");
    }
}

/// A mark takes its letter's bend ratio with tracking and Desired Glyph Scaling, even if shaping
/// removes a nonzero advance from the mark.
#[test]
fn a_mark_with_tracking_uses_its_letters_bend_ratio() {
    for (effect, mark_advance, scaling) in [
        (PathEffect::Rainbow, 0.0, 100.0),
        (PathEffect::Skew, 0.0, 100.0),
        (PathEffect::Gravity, 0.0, 100.0),
        (PathEffect::Rainbow, 250.0, 100.0),
        (PathEffect::Rainbow, 250.0, 150.0),
    ] {
        let db = block_letters_with(500.0, mark_advance);
        let mut t = blocks_on_path("ᠠ\u{0301}", &circle(60.0), 0.25, effect);
        t.runs[0].style.tracking = 125.0;
        t.para.justification.glyph_scaling = [scaling; 3];
        t.path_spacing = 20.0;
        let l = layout(&db, &t);
        let [letter, mark] = l.glyphs.as_slice() else { panic!("{effect:?}: expected a letter and a mark") };
        assert_eq!(letter.byte, mark.byte);
        assert!((letter.advance - BLOCK * scaling / 100.0).abs() < 1e-6, "{effect:?}: {}", letter.advance);
        assert!((mark.advance - 3.0 * scaling / 100.0).abs() < 1e-6, "{effect:?}: {}", mark.advance);
        let a = letter.bend.expect("the letter bends");
        let b = mark.bend.expect("the mark bends");
        assert!((a.step - a.advance).abs() > 0.5, "{effect:?}: Spacing changes the letter's step");
        assert!((b.s - a.s - a.step).abs() < 1e-6, "{effect:?}: the mark uses its own pen");
        assert_eq!((b.step, b.advance), (a.step, a.advance), "{effect:?}");
    }
}

/// A letter that straddles the wrap stays straight. The next letter bends on the first subpath.
#[test]
fn letters_over_the_wrap_of_a_closed_compound_path() {
    let db = block_letters();
    let mut two = circle(60.0).to_bezpath();
    two.extend(kurbo::Circle::new((500.0, 0.0), 60.0).to_path(1e-3));
    let path = craft_geom::PathData::from_bezpath(&two);
    let ap = craft_geom::ArcPath::new(&path);
    assert!(ap.is_closed());
    let start = (ap.len() - 0.75 * BLOCK) / ap.len();
    for effect in [PathEffect::Rainbow, PathEffect::Skew, PathEffect::Gravity] {
        let mut t = blocks_on_path("سلم", &path, start, effect);
        t.para.justify = vectorcraft_doc::Justify::Left;
        let l = layout(&db, &t);
        assert_eq!(l.glyphs.len(), 3, "{effect:?}");
        let over = &l.glyphs[0];
        assert!(over.bend.is_none(), "{effect:?}: the first letter crosses the wrap");
        assert!(over.outline.bounding_box().x0 > 400.0, "{effect:?}: the first letter stays on the second subpath");
        let next = &l.glyphs[1];
        let bend = next.bend.expect("the next letter bends on the first subpath");
        assert!((bend.s - ap.len() - 0.25 * BLOCK).abs() < 1e-6, "{effect:?}: {bend:?}");
        let ink = next.outline.bounding_box();
        assert!(ink.x0 > -70.0 && ink.x1 < 70.0, "{effect:?}: {ink:?}");
    }
}

/// Spacing closes up the glyphs that fan out round the outside of a curve. A word that stands as one
/// straight block takes its whole width there, so the words beside it stay clear of it.
#[test]
fn spacing_keeps_the_width_of_joined_words() {
    let db = block_letters();
    for effect in [PathEffect::Ribbon3d, PathEffect::StairStep] {
        let room = |spacing: f64| {
            let mut t = blocks_on_path("سلم", &circle(60.0), 0.6, effect);
            t.path_spacing = spacing;
            layout(&db, &t).path_fill.map(|(takes, _)| takes)
        };
        assert_eq!(room(20.0), room(0.0), "{effect:?}");
        assert!(room(0.0).is_some_and(|takes| (takes - 3.0 * BLOCK).abs() < 1e-6), "{effect:?}: {:?}", room(0.0));
    }
}

/// Letters that Character Rotation turns don't join, so Stair Step steps each one on its own, where
/// it puts the same letters unturned on one level.
#[test]
fn turned_letters_step_on_their_own() {
    let (db, slope) = (block_letters(), craft_geom::PathData::from_bezpath(&kurbo::Line::new((0.0, 0.0), (300.0, 300.0)).to_path(1e-3)));
    let levels = |rotation: f64| {
        let mut t = blocks_on_path("سلم", &slope, 0.25, PathEffect::StairStep);
        t.runs[0].style.rotation = rotation;
        let ys: Vec<f64> = layout(&db, &t).glyphs.iter().map(|g| g.origin.y).collect();
        assert_eq!(ys.len(), 3);
        ys.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f64::max)
    };
    assert!(levels(0.0) < 1e-9);
    assert!(levels(30.0) > BLOCK * 0.5);
}
