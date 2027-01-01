//! Inline graphics in text: a symbol's art laid out like a glyph.

use crate::*;
use craft_geom::PathData;
use kurbo::{Affine, Shape};
use vectorcraft_doc::text::INLINE_CHAR;
use vectorcraft_doc::{CharStyle, InlineArt, Justify, TextKind, TextRun};

use crate::edit;

fn db() -> &'static FontDb {
    static DB: std::sync::OnceLock<FontDb> = std::sync::OnceLock::new();
    DB.get_or_init(|| FontDb::with_font_dirs(vec![]))
}

fn style(size: f64) -> CharStyle {
    CharStyle { size, ..CharStyle::default() }
}

/// Art 20 × 10 (2:1), as a symbol's resolved bounds.
fn art(scale: f64) -> InlineArt {
    InlineArt { scale, bounds: Some(Rect::new(-10.0, -5.0, 10.0, 5.0)), ..InlineArt::new("mana") }
}

/// Point type: `before`, the inline graphic, `after`.
fn text(before: &str, a: InlineArt, after: &str, size: f64) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, before, style(size));
    t.runs.push(TextRun::inline(a, style(size)));
    t.runs.push(TextRun::new(after, style(size)));
    t
}

fn inline_glyph(l: &TextLayout) -> &PositionedGlyph {
    l.glyphs.iter().find(|g| g.run == 1).expect("inline glyph")
}

/// Text typed after an inline graphic, or over it, has the leading of the text around it.
#[test]
fn typed_text_does_not_take_a_graphics_leading() {
    let led = |t: &mut TextObject, leading: [Option<f64>; 3]| {
        assert_eq!(t.runs.len(), 3);
        for (r, l) in t.runs.iter_mut().zip(leading) {
            r.style.leading = l;
        }
    };
    let typed = |t: &TextObject, start: usize, end: usize| edit::insertion_style(&t.runs, start, end);
    let after = 1 + INLINE_CHAR.len_utf8();
    let mut t = text("A", art(1.0), "B", 20.0);
    led(&mut t, [Some(24.0), Some(400.0), Some(30.0)]);
    assert_eq!(typed(&t, after, after).leading, Some(24.0));
    assert_eq!(typed(&t, 1, after).leading, Some(24.0), "over the graphic");
    assert_eq!(typed(&t, after, after + 1).leading, Some(30.0), "over the text after it");
    // Nothing before the graphic: the text after it.
    let mut t = text("", art(1.0), "B", 20.0);
    led(&mut t, [Some(24.0), Some(400.0), Some(30.0)]);
    assert_eq!(typed(&t, after - 1, after - 1).leading, Some(30.0));
    // The graphic alone: Auto.
    let mut t = text("", art(1.0), "", 20.0);
    led(&mut t, [Some(24.0), Some(400.0), Some(30.0)]);
    let style = typed(&t, after - 1, after - 1);
    assert_eq!((style.leading, style.size), (None, 20.0));
}

#[test]
fn inline_art_advances_by_its_scaled_width_and_centres_on_the_cap_height() {
    let t = text("A", art(1.0), "B", 20.0);
    let l = layout(db(), &t);
    let g = inline_glyph(&l);
    // 20 pt tall → 40 pt wide (2:1), no outline of its own.
    assert!((g.advance - 40.0).abs() < 1e-6, "{}", g.advance);
    assert!(g.outline.elements().is_empty());
    assert_eq!(g.len, INLINE_CHAR.len_utf8());
    assert_eq!(l.inlines.len(), 1);
    let ig = &l.inlines[0];
    assert_eq!((ig.run, ig.byte, ig.glyph), (1, 1, l.glyphs.iter().position(|g| g.run == 1).unwrap()));
    // Left edge on the pen; vertical centre half the cap height above the baseline.
    let face = db().face("Source Sans 3", "Regular").unwrap();
    let cap = face.cap_height * 20.0 / face.upem;
    let b = ig.bounds;
    assert!((b.x0 - g.origin.x).abs() < 1e-6 && (b.width() - 40.0).abs() < 1e-6 && (b.height() - 20.0).abs() < 1e-6, "{b:?}");
    assert!((b.center().y + cap * 0.5).abs() < 1e-6, "{b:?} cap {cap}");
    // The art's transform maps its bounds there.
    let mapped = ig.xf.transform_rect_bbox(Rect::new(-10.0, -5.0, 10.0, 5.0));
    assert!((mapped.x0 - b.x0).abs() < 1e-6 && (mapped.y1 - b.y1).abs() < 1e-6);
    // `B` follows it; the layout bounds include it.
    let next = l.glyphs.iter().find(|g| g.run == 2).unwrap();
    assert!((next.origin.x - (g.origin.x + 40.0)).abs() < 1e-6);
    assert!(l.bounds.contains(b.origin()) && l.bounds.x1 >= b.x1 - 1e-9);
}

#[test]
fn shift_tracking_and_missing_symbols() {
    let up = InlineArt { baseline_shift: 4.0, ..art(1.0) };
    let a = layout(db(), &text("A", art(1.0), "B", 20.0)).inlines[0].bounds;
    let b = layout(db(), &text("A", up, "B", 20.0)).inlines[0].bounds;
    assert!((a.y0 - b.y0 - 4.0).abs() < 1e-6, "{a:?} {b:?}");
    // Tracking adds to the advance as it does after a glyph.
    let mut t = text("A", art(1.0), "B", 20.0);
    t.runs[1].style.tracking = 100.0;
    assert!((inline_glyph(&layout(db(), &t)).advance - 42.0).abs() < 1e-6);
    // At 50% Horizontal Scale the tracking adds half as much, as after a glyph; the art keeps its
    // width.
    t.runs[1].style.h_scale = 50.0;
    assert!((inline_glyph(&layout(db(), &t)).advance - 41.0).abs() < 1e-6);
    // Unresolved (missing symbol): a square of the height, nothing to draw.
    let t = text("A", InlineArt::new("gone"), "B", 20.0);
    let l = layout(db(), &t);
    assert!((inline_glyph(&l).advance - 20.0).abs() < 1e-6);
    assert!(l.inlines.is_empty());
    // Junk numbers stay finite.
    let t = text("A", InlineArt { scale: f64::NAN, baseline_shift: f64::INFINITY, ..art(1.0) }, "B", 20.0);
    let l = layout(db(), &t);
    assert!(l.bounds.is_finite() && l.glyphs.iter().all(|g| g.advance.is_finite()));
}

#[test]
fn tall_inline_art_opens_up_its_line() {
    let plain = layout(db(), &text("Ab", art(1.0), "cd", 20.0));
    let tall = layout(db(), &text("Ab", art(3.0), "cd", 20.0));
    let face = db().face("Source Sans 3", "Regular").unwrap();
    let cap = face.cap_height * 20.0 / face.upem;
    // At scale 1 the art stays inside the font's ascent and descent: the line doesn't change.
    let font_only = layout(db(), &TextObject::point(Point::ZERO, "Abcd", style(20.0)));
    assert!((plain.lines[0].ascent - font_only.lines[0].ascent).abs() < 1e-6);
    assert!((plain.lines[0].descent - font_only.lines[0].descent).abs() < 1e-6);
    // 60 pt tall: half above the cap-height middle, half below.
    assert!((tall.lines[0].ascent - (cap * 0.5 + 30.0)).abs() < 1e-6, "{:?}", tall.lines[0]);
    assert!((tall.lines[0].descent - (30.0 - cap * 0.5)).abs() < 1e-6);
    // A second line moves down by the taller leading (Auto: 120% of the size) only where the
    // art is; the line's band (caret, selection, hit testing) covers the art.
    let mut t = text("Ab", art(3.0), "cd\nef", 20.0);
    t.runs[1].style.leading = None;
    let l = layout(db(), &t);
    assert_eq!(l.lines.len(), 2);
    let (top, bottom) = caret_position(&l, 3);
    assert!(top.y <= l.inlines[0].bounds.y0 + 1e-6 && bottom.y >= l.inlines[0].bounds.y1 - 1e-6);
    let mid = l.inlines[0].bounds.center();
    assert_eq!(l.line_of(hit_byte(&l, mid)), 0);
}

#[test]
fn line_breaking_moves_an_inline_graphic_like_a_word() {
    // The frame is just wider than "tap tap ": the 40 pt graphic doesn't fit after it.
    let w: f64 = layout(db(), &TextObject::point(Point::ZERO, "tap tap ", style(20.0))).glyphs.iter().map(|g| g.advance).sum();
    let frame = Rect::new(0.0, 0.0, w + 10.0, 200.0);
    let area = |t: &mut TextObject| {
        t.kind = TextKind::Area { frame: PathData::from_bezpath(&frame.to_path(0.1)) };
        t.xf = Affine::IDENTITY;
        t.para.justify = Justify::Left;
    };
    let mut t = text("tap tap ", art(1.0), " done", 20.0);
    area(&mut t);
    let l = layout(db(), &t);
    let g = inline_glyph(&l);
    assert_eq!(g.line, 1, "the graphic wraps to the next line");
    // It starts that line, at the frame's left edge, its art with it.
    assert!((g.origin.x - l.lines[1].x0).abs() < 1e-6 && l.lines[1].x0.abs() < 1e-6);
    assert!((l.inlines[0].bounds.x0 - g.origin.x).abs() < 1e-6);
    assert!(l.inlines[0].bounds.center().y > l.lines[0].baseline);
    // No break between the graphic and punctuation stuck to it.
    let mut t2 = text("tap tap ", art(1.0), ".", 20.0);
    area(&mut t2);
    let l2 = layout(db(), &t2);
    assert_eq!(l2.glyphs.iter().find(|g| g.run == 2).unwrap().line, inline_glyph(&l2).line);
}

#[test]
fn inline_art_on_a_path_and_in_vertical_type_moves_with_the_text() {
    let mut t = text("ab", art(1.0), "cd", 20.0);
    let path = kurbo::Line::new((0.0, 0.0), (400.0, 0.0)).to_path(0.1);
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
    let l = layout(db(), &t);
    assert_eq!(l.inlines.len(), 1);
    let g = inline_glyph(&l);
    assert!((l.inlines[0].bounds.x0 - g.origin.x).abs() < 1e-6);
    let mut v = text("ab", art(1.0), "cd", 20.0);
    v.vertical = true;
    let l = layout(db(), &v);
    assert_eq!(l.inlines.len(), 1);
    assert!(l.bounds.contains(l.inlines[0].bounds.center()));
}

#[test]
fn vertical_inline_art_turns_with_the_column_and_advances_by_its_width() {
    let mut t = text("ab", art(1.0), "cd", 20.0);
    let horizontal = layout(db(), &t).inlines[0].bounds;
    t.vertical = true;
    let l = layout(db(), &t);
    let vertical = l.inlines[0].bounds;
    let g = inline_glyph(&l);
    assert!((vertical.width() - horizontal.height()).abs() < 1e-6);
    assert!((vertical.height() - horizontal.width()).abs() < 1e-6);
    assert!(!g.upright && (g.advance - horizontal.width()).abs() < 1e-6);
}

#[test]
fn snapping_moves_inline_art_with_its_glyph() {
    let mut l = layout(db(), &text("A", art(1.0), "B", 20.0));
    let before = (l.inlines[0].bounds, inline_glyph(&l).origin);
    l.snap_to_pixels(Affine::translate((0.3, 0.3)));
    let after = (l.inlines[0].bounds, inline_glyph(&l).origin);
    let d = after.1 - before.1;
    assert!(((after.0.x0 - before.0.x0) - d.x).abs() < 1e-9 && ((after.0.y0 - before.0.y0) - d.y).abs() < 1e-9);
}

#[test]
fn editing_keeps_inline_runs_whole() {
    let t = text("ab", art(1.0), "cd", 12.0);
    let mut runs = t.runs.clone();
    // Same style on both sides: the plain runs still never merge into the graphic.
    edit::normalize(&mut runs);
    assert_eq!(runs.len(), 3);
    assert!(runs[1].inline.is_some() && runs[1].text == INLINE_CHAR.to_string());
    // Typing next to it makes plain text.
    let caret = edit::replace_range(&mut runs, 5, 5, "X");
    assert_eq!(caret, 6);
    assert_eq!(runs.len(), 3);
    assert_eq!(runs[2].text, "Xcd");
    let caret = edit::replace_range(&mut runs, 2, 2, "Y");
    assert_eq!((caret, runs[0].text.as_str()), (3, "abY"));
    // An offset inside its character lands before it: nothing splits it.
    let plain: String = runs.iter().map(|r| r.text.as_str()).collect();
    let at = plain.find(INLINE_CHAR).unwrap();
    edit::replace_range(&mut runs, at + 1, at + 1, "Z");
    assert!(runs.iter().any(|r| r.inline.is_some() && r.text == INLINE_CHAR.to_string()));
    // Backspace over it (its one character) removes the whole graphic.
    let plain: String = runs.iter().map(|r| r.text.as_str()).collect();
    let at = plain.find(INLINE_CHAR).unwrap();
    let prev = edit::prev_char(&plain, at + INLINE_CHAR.len_utf8());
    assert_eq!(prev, at);
    edit::replace_range(&mut runs, prev, at + INLINE_CHAR.len_utf8(), "");
    assert!(runs.iter().all(|r| r.inline.is_none()));
    assert!(!runs.iter().any(|r| r.text.contains(INLINE_CHAR)));
}

#[test]
fn copying_keeps_the_graphic_and_plain_text_shows_the_replacement_character() {
    let t = text("ab", art(2.0), "cd", 12.0);
    let copy = edit::slice_runs(&t.runs, 1, 6);
    let plain: String = copy.iter().map(|r| r.text.as_str()).collect();
    assert_eq!(plain, format!("b{INLINE_CHAR}c"));
    assert_eq!(copy[1].inline.as_ref().map(|a| a.scale), Some(2.0));
    // Half of its character is nothing (no empty graphic runs).
    let half = edit::slice_runs(&t.runs, 2, 3);
    assert!(half.is_empty(), "{half:?}");
    // Pasting it back keeps it.
    let mut runs = t.runs.clone();
    edit::replace_range_styled(&mut runs, 0, 0, &copy);
    assert_eq!(runs.iter().filter(|r| r.inline.is_some()).count(), 2);
}

#[test]
fn malformed_inline_runs_are_plain_text() {
    let mut runs = vec![TextRun { text: "abc".into(), style: style(12.0), inline: Some(art(1.0)) }];
    edit::normalize(&mut runs);
    assert!(runs[0].inline.is_none());
    let mut t = TextObject::point(Point::ZERO, "", style(12.0));
    t.runs = vec![TextRun { text: format!("{INLINE_CHAR}{INLINE_CHAR}"), style: style(12.0), inline: Some(art(1.0)) }];
    let l = layout(db(), &t);
    assert!(l.inlines.is_empty());
}

/// An inline graphic is an object replacement character (U+FFFC, a bidi neutral): in right-to-left
/// text it takes the direction of the text around it and the line's reordering places it, between
/// two Hebrew words in reading order (right to left); between two English words set right to left
/// it stays between them.
#[test]
fn inline_art_in_a_right_to_left_paragraph_is_placed_by_the_bidi_reordering() {
    use vectorcraft_doc::ParaDirection;
    let db = FontDb::global();
    let order = |before: &str, after: &str, direction: Option<ParaDirection>| {
        let mut t = text(before, art(1.0), after, 20.0);
        (t.para.justify, t.para.direction) = (Justify::Auto, direction);
        let l = layout(db, &t);
        let x = |run: usize| l.glyphs.iter().filter(|g| g.run == run).map(|g| g.origin.x).fold(f64::NAN, f64::min);
        let g = inline_glyph(&l).clone();
        assert_eq!(l.inlines.len(), 1);
        // The art sits at its glyph, inside the line.
        assert!((l.inlines[0].bounds.x0 - g.origin.x).abs() < 1e-6, "{:?} {g:?}", l.inlines[0]);
        (x(0), g.origin.x, x(2), g.rtl, l.lines[0].rtl)
    };
    // Hebrew: the first word on the right, the graphic left of it, the second word further left.
    let (first, inline, second, inline_rtl, line_rtl) = order("שלום ", " עולם", None);
    assert!(line_rtl && inline_rtl);
    assert!(second < inline && inline < first, "{second} < {inline} < {first}");
    // English set right to left: the words keep their order with the graphic between them.
    let (first, inline, second, inline_rtl, line_rtl) = order("Hello", "world", Some(ParaDirection::RightToLeft));
    assert!(line_rtl && !inline_rtl);
    assert!(first < inline && inline < second, "{first} < {inline} < {second}");
    // At the end of a right-to-left paragraph it is the leftmost thing on the line.
    let (first, inline, _, inline_rtl, _) = order("שלום", "", None);
    assert!(inline_rtl && inline < first);
}

/// A manual kerning value on an inline graphic's character spaces it from the next character in
/// reading order by the distance the same value spaces a letter of its size: left to right, right
/// to left and down a vertical column. The character before it keeps its place, and a graphic's 0
/// sets the text as no value does.
#[test]
fn manual_kerning_on_an_inline_graphic_spaces_it_like_a_letter() {
    let db = FontDb::global();
    // `before`, then the graphic (or `letter` in its place) with `kerning`, then `after`.
    let set = |before: &str, letter: Option<&str>, after: &str, kerning: Option<f64>, vertical: bool| {
        let mut t = TextObject::point(Point::ZERO, before, style(20.0));
        let st = CharStyle { kerning, ..style(20.0) };
        t.runs.push(match letter {
            Some(c) => TextRun::new(c, st),
            None => TextRun::inline(art(1.0), st),
        });
        t.runs.push(TextRun::new(after, style(20.0)));
        t.vertical = vertical;
        let l = layout(db, &t);
        let ink = |run: usize, last: bool| {
            let mut g: Vec<&PositionedGlyph> = l.glyphs.iter().filter(|g| g.run == run).collect();
            g.sort_by_key(|g| g.byte);
            let g = if last { g.last() } else { g.first() };
            g.expect("glyph").xf * Point::ZERO
        };
        assert_eq!(l.inlines.len(), usize::from(letter.is_none()));
        // Distance along the line: across the page, or down the column.
        let along = |a: Point, b: Point| if vertical { (b.y - a.y).abs() } else { (b.x - a.x).abs() };
        let (previous, middle, next) = (ink(0, true), ink(1, false), ink(2, false));
        (along(previous, middle), along(middle, next), l.glyphs.iter().map(|g| (g.origin, g.advance)).collect::<Vec<_>>())
    };
    for (before, letter, after, vertical) in [("A", "X", "B", false), ("אב", "ג", "דה", false), ("ab", "x", "cd", true)] {
        for letter in [None, Some(letter)] {
            let (before_plain, after_plain, plain) = set(before, letter, after, Some(0.0), vertical);
            let (before_kerned, after_kerned, _) = set(before, letter, after, Some(200.0), vertical);
            // 200/1000 em of 20 pt.
            assert!((after_kerned - after_plain - 4.0).abs() < 1e-6, "{before:?} {letter:?}: {after_plain} -> {after_kerned}");
            assert!((before_kerned - before_plain).abs() < 1e-6, "{before:?} {letter:?}: {before_plain} -> {before_kerned}");
            if letter.is_some() {
                // A letter's 0 also turns off its font's kerning pairs; a graphic has none.
                continue;
            }
            let (_, _, none) = set(before, letter, after, None, vertical);
            assert!(
                plain.iter().zip(&none).all(|(a, b)| (a.0 - b.0).hypot() < 1e-9 && (a.1 - b.1).abs() < 1e-9),
                "{before:?} {letter:?}: 0 sets the text as no value does"
            );
        }
    }
}

/// Character Alignment: an inline graphic's em box is its run's, whatever its scale. It moves with
/// its run's text when that is smaller than the line's largest characters, and a big graphic in
/// small text doesn't make its line's small characters move.
#[test]
fn character_alignment_treats_inline_art_as_a_character_of_its_run_size() {
    use vectorcraft_doc::CharAlign;
    let centre_y = |a: CharAlign, scale: f64, big: f64| {
        let mut t = TextObject::point(Point::ZERO, "M", style(big));
        t.runs.push(TextRun::inline(art(scale), CharStyle { char_align: a, ..style(20.0) }));
        t.runs.push(TextRun::new("x", CharStyle { char_align: a, ..style(20.0) }));
        let l = layout(db(), &t);
        let x = l.glyphs.iter().find(|g| g.run == 2).map(|g| g.origin.y).unwrap();
        (l.inlines[0].bounds.center().y, x)
    };
    let face = db().face("Source Sans 3", "Regular").unwrap();
    let c = face.ideographic_centre();
    // Next to a 40 pt character, the 20 pt run (graphic and letter alike) moves up by the same.
    let (roman, roman_x) = centre_y(CharAlign::RomanBaseline, 1.0, 40.0);
    for (a, k) in [(CharAlign::EmBoxTop, 0.5), (CharAlign::EmBoxCenter, 0.0), (CharAlign::EmBoxBottom, -0.5)] {
        let (y, x) = centre_y(a, 1.0, 40.0);
        let want = (c + k) * 20.0;
        assert!((roman - y - want).abs() < 1e-6, "{a:?}: {} vs {want}", roman - y);
        assert!(((roman_x - x) - (roman - y)).abs() < 1e-6, "{a:?}: the graphic moves with its run's letters");
    }
    // A 60 pt tall graphic in a line of 20 pt text: the line's largest em is still 20 pt, so
    // nothing moves.
    let (roman, roman_x) = centre_y(CharAlign::RomanBaseline, 3.0, 20.0);
    let (top, top_x) = centre_y(CharAlign::EmBoxTop, 3.0, 20.0);
    assert!((roman - top).abs() < 1e-6 && (roman_x - top_x).abs() < 1e-6);
}

/// Top-to-Top leading measures from the em box tops: an inline graphic's is its run's, so a line
/// with a tall graphic is spaced like its text (as Roman leading spaces it by its run's leading).
#[test]
fn top_to_top_leading_spaces_inline_art_by_its_run() {
    use vectorcraft_doc::LeadingModel;
    let lines = |scale: f64| {
        let mut t = text("Ab", art(scale), "cd\nef", 20.0);
        t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 400.0, 400.0).to_path(0.1)) };
        t.para.leading_model = LeadingModel::EmBoxTop;
        let l = layout(db(), &t);
        assert_eq!(l.lines.len(), 2);
        (l.lines[0].baseline, l.lines[1].baseline)
    };
    let (small0, small1) = lines(1.0);
    let (tall0, tall1) = lines(3.0);
    assert!((small0 - tall0).abs() < 1e-6 && (small1 - tall1).abs() < 1e-6, "{small0} {small1} / {tall0} {tall1}");
}

/// A pushed-in line closes the gaps next to its CJK characters and leaves the gap after inline art
/// open. Needs a font with full-width Japanese (skipped without one).
#[test]
fn a_pushed_in_line_leaves_the_gap_after_inline_art() {
    let mut t = TextObject::point(Point::ZERO, "一二", style(20.0));
    t.xf = Affine::IDENTITY;
    t.runs.push(TextRun::inline(art(0.5), style(20.0)));
    t.runs.push(TextRun::new("四五六七八九十一二三四五」六", style(20.0)));
    t.para.kinsoku_type = vectorcraft_doc::KinsokuShoriType::PushInFirst;
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 300.0, 200.0).to_path(0.1)) };
    let l = layout(FontDb::global(), &t);
    if super::vertical::no_full_width_japanese_fonts(l.glyphs[0].advance) {
        return;
    }
    assert!(l.glyphs[1].advance < 20.0 - 0.5, "the other gaps close up: {}", l.glyphs[1].advance);
    let art = inline_glyph(&l);
    assert!((art.advance - 20.0).abs() < 1e-6, "the art keeps its advance: {}", art.advance);
}

/// A line measured by its cap height has room for all of a graphic in it, a tall one or one raised by
/// its Baseline Shift: the graphic's corners are inside a round frame.
#[test]
fn a_tall_or_raised_graphic_stays_inside_a_round_frame() {
    let circle = kurbo::Circle::new((200.0, 200.0), 200.0);
    for (scale, raised) in [(3.0, 0.0), (1.0, 12.0)] {
        let mut t = text("", art(scale), "B", 20.0);
        t.runs[1].style.baseline_shift = raised;
        t.set_new_frame(PathData::from_bezpath(&circle.to_path(0.01)));
        let l = layout(db(), &t);
        let [graphic] = l.inlines.as_slice() else { panic!("{} graphics", l.inlines.len()) };
        let b = graphic.bounds;
        for (x, y) in [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)] {
            assert!((Point::new(x, y) - circle.center).hypot() <= circle.radius + 0.5, "scale {scale}, raised {raised}: {b:?}");
        }
    }
}

/// The corners of the one graphic of `t`, set in a circle of radius 200, that are outside the circle.
fn corners_outside_the_circle(t: &mut TextObject, from_file: bool) -> Vec<Point> {
    let circle = kurbo::Circle::new((200.0, 200.0), 200.0);
    t.set_new_frame(PathData::from_bezpath(&circle.to_path(0.01)));
    if from_file {
        t.cap_height_lines = false;
        t.keep_source_lines(vec![t.plain_text().len()], vec![]);
        assert!(t.source_lines_in_use().is_some());
    }
    let l = layout(db(), t);
    assert_eq!((l.lines.len(), l.inlines.len()), (1, 1));
    let b = l.inlines[0].bounds;
    let corners = [(b.x0, b.y0), (b.x1, b.y0), (b.x0, b.y1), (b.x1, b.y1)];
    corners.map(Point::from).into_iter().filter(|&p| (p - circle.center).hypot() > circle.radius + 0.5).collect()
}

/// A line kept from a file is measured by its cap height in type without that setting too, and has
/// room for all of a tall graphic.
#[test]
fn a_tall_graphic_on_a_line_kept_from_a_file_stays_inside_a_round_frame() {
    let mut t = text("", art(3.0), "B", 20.0);
    assert_eq!(corners_outside_the_circle(&mut t, true), []);
}

/// A graphic that Character Alignment raises beside a larger character has room where it is drawn.
#[test]
fn a_graphic_aligned_with_a_larger_character_stays_inside_a_round_frame() {
    use vectorcraft_doc::{CharAlign, Composer};
    for composer in [Composer::EveryLine, Composer::SingleLine] {
        for align in [CharAlign::RomanBaseline, CharAlign::EmBoxTop, CharAlign::IcfTop, CharAlign::EmBoxBottom] {
            for from_file in [false, true] {
                let mut t = text("", art(1.0), "B", 20.0);
                t.runs[1].style.char_align = align;
                t.runs[2].style.size = 60.0;
                t.para.composer = composer;
                assert_eq!(corners_outside_the_circle(&mut t, from_file), [], "{composer:?}, {align:?}, from a file: {from_file}");
            }
        }
    }
}

/// In a rectangular frame, the first line goes down for a graphic that Character Alignment raises
/// beside a larger character, with every First Baseline but Fixed: as far as keeps the graphic inside
/// the frame, and no further than it is raised. The next line follows at its usual distance.
#[test]
fn a_raised_graphic_moves_the_first_line_of_a_rectangular_frame_down() {
    use vectorcraft_doc::{CharAlign, LeadingModel};
    let face = db().face("Source Sans 3", "Regular").expect("the default face");
    // The graphic's run is 40 pt smaller than the character beside it.
    let raised_by = |k: f64| ((face.ideographic_centre() + k) * 40.0).max(0.0);
    let measure = |align: CharAlign, scale: f64, first: FirstBaseline, model: LeadingModel| {
        let mut t = text("", art(scale), "B\nx", 20.0);
        t.runs[1].style.char_align = align;
        t.runs[2].style.size = 60.0;
        t.para.leading_model = model;
        t.set_new_frame(PathData::from_bezpath(&Rect::new(0.0, 0.0, 400.0, 400.0).to_path(0.1)));
        t.area.first_baseline = first;
        t.area.first_baseline_min = if first == FirstBaseline::Fixed { 30.0 } else { 0.0 };
        let l = layout(db(), &t);
        let ([graphic], [one, two]) = (l.inlines.as_slice(), l.lines.as_slice()) else {
            panic!("{} graphics, {} lines", l.inlines.len(), l.lines.len())
        };
        (one.baseline, one.baseline - graphic.bounds.y0, two.baseline - one.baseline)
    };
    for (first, model) in [
        (FirstBaseline::Ascent, LeadingModel::default()),
        (FirstBaseline::CapHeight, LeadingModel::default()),
        (FirstBaseline::XHeight, LeadingModel::default()),
        (FirstBaseline::Leading, LeadingModel::default()),
        (FirstBaseline::EmBoxHeight, LeadingModel::default()),
        (FirstBaseline::Fixed, LeadingModel::default()),
        (FirstBaseline::Ascent, LeadingModel::EmBoxTop),
        (FirstBaseline::Fixed, LeadingModel::EmBoxTop),
    ] {
        // Graphics 20 pt and 80 pt tall: the small one stays below the letters' tops.
        for scale in [1.0, 4.0] {
            let (baseline, top, gap) = measure(CharAlign::RomanBaseline, scale, first, model);
            for (align, k) in [(CharAlign::EmBoxTop, 0.5), (CharAlign::EmBoxCenter, 0.0), (CharAlign::EmBoxBottom, -0.5)] {
                let case = format!("{first:?}, {model:?}, {align:?}, scale {scale}");
                let (moved, raised_top, moved_gap) = measure(align, scale, first, model);
                let up = raised_by(k);
                if up > 0.0 {
                    assert!((raised_top - top - up).abs() < 1e-6, "{case}: the graphic is raised by {up}: {top} {raised_top}");
                }
                let moves = first != FirstBaseline::Fixed && up > 0.0;
                let expected = if moves { baseline.max((top + up).min(baseline + up)) } else { baseline };
                assert!((moved - expected).abs() < 1e-6, "{case}: {moved}, not {expected}");
                assert!((moved_gap - gap).abs() < 1e-6, "{case}: the next line follows at {moved_gap}, not {gap}");
            }
        }
    }
    // The tall graphic fits below the top of the frame on the Roman baseline, and still does raised.
    let (roman, top, _) = measure(CharAlign::RomanBaseline, 4.0, FirstBaseline::Leading, LeadingModel::default());
    let (raised, raised_top, _) = measure(CharAlign::EmBoxTop, 4.0, FirstBaseline::Leading, LeadingModel::default());
    assert!(top < roman && raised > roman + 1.0, "{top} {roman} {raised}");
    assert!((raised - raised_top).abs() < 1e-6, "its top is at the top of the frame: {raised} {raised_top}");
}

/// The first line goes down as far as the raised graphic that needs the most room: each from where
/// its Baseline Shift draws it, and no further than it is raised itself, from a baseline that holds
/// the least distance.
#[test]
fn a_first_line_goes_down_for_the_raised_graphic_that_needs_the_most() {
    use vectorcraft_doc::CharAlign;
    let face = db().face("Source Sans 3", "Regular").expect("the default face");
    for (case, graphics, min) in [
        ("raised by its Baseline Shift too", vec![(20.0, 1.0, 15.0)], 0.0),
        ("lowered by its Baseline Shift", vec![(20.0, 2.0, -10.0)], 0.0),
        ("a tall graphic raised a little beside a small one raised a lot", vec![(55.0, 2.0, 0.0), (10.0, 1.0, 0.0)], 0.0),
        ("a least distance past the cap height", vec![(55.0, 1.0, 0.0)], 45.0),
    ] {
        let laid = |align: CharAlign| {
            let mut t = TextObject::point(Point::ZERO, "B", style(60.0));
            for &(size, scale, shift) in &graphics {
                t.runs.push(TextRun::inline(art(scale), CharStyle { char_align: align, baseline_shift: shift, ..style(size) }));
            }
            t.set_new_frame(PathData::from_bezpath(&Rect::new(0.0, 0.0, 600.0, 400.0).to_path(0.1)));
            (t.area.first_baseline, t.area.first_baseline_min) = (FirstBaseline::CapHeight, min);
            let l = layout(db(), &t);
            assert_eq!((l.lines.len(), l.inlines.len()), (1, graphics.len()), "{case}");
            let baseline = l.lines[0].baseline;
            (baseline, l.inlines.iter().map(|graphic| baseline - graphic.bounds.y0).collect::<Vec<_>>())
        };
        let (plain, _) = laid(CharAlign::RomanBaseline);
        let (moved, tops) = laid(CharAlign::EmBoxTop);
        let needs = tops.iter().zip(&graphics).map(|(top, (size, ..))| top.min(plain + (face.ideographic_centre() + 0.5) * (60.0 - size)));
        let expected = needs.fold(plain, f64::max);
        assert!(expected > plain + 1.0, "{case}: the line has to move: {plain} {tops:?}");
        assert!((moved - expected).abs() < 1e-6, "{case}: {moved}, not {expected}");
    }
}

/// The first line of a later column is set as a first line, also where the text runs on into that
/// column because its line does not fit in the one before.
#[test]
fn a_raised_graphic_that_starts_a_later_column_stays_inside_it() {
    use vectorcraft_doc::CharAlign;
    let laid = |before: &str, columns: usize| {
        let mut t = text(before, art(2.0), "B", 20.0);
        t.runs[1].style.char_align = CharAlign::EmBoxTop;
        t.runs[2].style.size = 60.0;
        for run in &mut t.runs {
            run.style.leading = Some(30.0);
        }
        t.set_new_frame(PathData::from_bezpath(&Rect::new(0.0, 0.0, 220.0 * columns as f64 - 20.0, 100.0).to_path(0.1)));
        (t.area.columns, t.area.gutter) = (columns, 20.0);
        layout(db(), &t)
    };
    let (alone, two) = (laid("", 1), laid("x\nx\nx\n", 2));
    assert_eq!(two.lines.iter().map(|l| l.region).collect::<Vec<_>>(), [0, 0, 0, 1]);
    assert!((two.lines[3].baseline - alone.lines[0].baseline).abs() < 1e-6, "{} {}", two.lines[3].baseline, alone.lines[0].baseline);
    assert!(two.inlines[0].bounds.y0 > -1e-6, "the graphic is inside the column: {:?}", two.inlines[0].bounds);
}

/// Under a flat top edge, a line whose first baseline is fixed moves down until a graphic raised by
/// its Baseline Shift is inside the frame.
#[test]
fn a_raised_graphic_stays_inside_a_flat_topped_frame() {
    let mut frame = kurbo::BezPath::new();
    frame.move_to((0.0, 0.0));
    frame.line_to((300.0, 0.0));
    frame.line_to((250.0, 150.0));
    frame.line_to((50.0, 150.0));
    frame.close_path();
    let bounds = frame.bounding_box();
    let mut t = text("", art(1.0), "B", 20.0);
    t.runs[1].style.baseline_shift = 18.0;
    t.set_new_frame(PathData::from_bezpath(&frame));
    t.area.first_baseline = FirstBaseline::Fixed;
    t.area.first_baseline_min = 12.0;
    let l = layout(db(), &t);
    let [graphic] = l.inlines.as_slice() else { panic!("{} graphics", l.inlines.len()) };
    let b = graphic.bounds;
    assert!(b.y0 >= bounds.y0 - 0.01 && b.y1 <= bounds.y1 + 0.01, "{b:?} outside {bounds:?}");
}

/// An underlined inline graphic has the bar that the letters beside it have, whatever the size of its
/// art.
#[test]
fn an_inline_graphic_is_underlined_as_the_letters_beside_it_are() {
    for scale in [1.0, 3.0] {
        let mut t = text("A", art(scale), "B", 20.0);
        t.runs.iter_mut().for_each(|r| r.style.underline = true);
        let l = layout(db(), &t);
        let bars: Vec<(usize, Rect)> = decorations(&l, db(), &t).iter().map(|(run, bar)| (*run, bar.bounding_box())).collect();
        assert_eq!(bars.iter().map(|(run, _)| *run).collect::<Vec<_>>(), [0, 1, 2]);
        let (letter, graphic) = (bars[0].1, bars[1].1);
        assert!((graphic.y0 - letter.y0).abs() < 1e-6 && (graphic.y1 - letter.y1).abs() < 1e-6, "scale {scale}: {graphic:?}, {letter:?}");
        assert!((graphic.width() - inline_glyph(&l).advance).abs() < 1e-6, "scale {scale}: {graphic:?}");
    }
}

/// An underlined inline graphic in a warichu block has the bar that the letters of the block have, at
/// each Warichu Settings Scale.
#[test]
fn a_warichu_inline_graphic_is_underlined_at_the_size_it_is_set_at() {
    for percent in [30.0, 50.0, 100.0] {
        let mut t = text("a", art(1.0), "b", 40.0);
        for r in &mut t.runs {
            (r.style.underline, r.style.warichu, r.style.warichu_lines, r.style.warichu_scale) = (true, true, 1, percent);
        }
        let l = layout(db(), &t);
        let bars: Vec<(usize, Rect)> = decorations(&l, db(), &t).iter().map(|(run, bar)| (*run, bar.bounding_box())).collect();
        assert_eq!(bars.iter().map(|(run, _)| *run).collect::<Vec<_>>(), [0, 1, 2], "{percent}%");
        let (letter, graphic) = (bars[0].1, bars[1].1);
        assert!((graphic.y0 - letter.y0).abs() < 1e-6 && (graphic.y1 - letter.y1).abs() < 1e-6, "{percent}%: {graphic:?}, {letter:?}");
    }
}

#[test]
fn inline_art_moves_with_vertically_aligned_lines() {
    use vectorcraft_doc::text::{AreaOptions, VerticalAlign};
    // A rectangle (lines shift) and a triangle (text flows again lower down).
    let rect = Rect::new(0.0, 0.0, 400.0, 400.0).to_path(0.1);
    let mut tri = kurbo::BezPath::new();
    tri.move_to((0.0, 0.0));
    tri.line_to((800.0, 0.0));
    tri.line_to((400.0, 400.0));
    tri.close_path();
    for frame in [rect, tri] {
        for align in [VerticalAlign::Center, VerticalAlign::Bottom] {
            let mut t = text("A", art(1.0), "B", 20.0);
            t.kind = TextKind::Area { frame: PathData::from_bezpath(&frame) };
            t.area = AreaOptions { vertical_align: align, ..AreaOptions::default() };
            let l = layout(db(), &t);
            assert_eq!(l.inlines.len(), 1, "{align:?}");
            let g = inline_glyph(&l);
            let line = &l.lines[g.line];
            assert!(line.baseline > 100.0, "{align:?}: not aligned, baseline {}", line.baseline);
            // Still centred on the cap height above its (moved) baseline.
            let face = db().face("Source Sans 3", "Regular").unwrap();
            let cap = face.cap_height * 20.0 / face.upem;
            let b = l.inlines[0].bounds;
            assert!((b.center().y - (line.baseline - cap * 0.5)).abs() < 1e-6, "{align:?}: {b:?} baseline {}", line.baseline);
            assert!((b.x0 - g.origin.x).abs() < 1e-6, "{align:?}: {b:?}");
        }
    }
}
