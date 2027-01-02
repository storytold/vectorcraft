//! Direction, source-cluster and editing regressions; no RTL font assets required.
use crate::*;
use kurbo::{Affine, BezPath, Point, Rect, Shape};
use std::ops::Range;
use std::sync::Arc;
use vectorcraft_doc::{CharStyle, ParaDirection, TextKind, TextRun};

fn text_layout(s: &str) -> TextLayout {
    layout(FontDb::global(), &TextObject::point(Point::ZERO, s, CharStyle::default()))
}

fn arabic_test_face(test: &str) -> Option<Arc<FontFace>> {
    let db = FontDb::global();
    // OpenType (GSUB) shaping only: AAT fonts such as macOS's Geeza Pro shape with `morx`, which
    // takes no context from outside the run, so their joining across a style boundary differs.
    let opentype = |face: &FontFace| {
        use skrifa::raw::TableProvider;
        face.skrifa().is_some_and(|f| f.gsub().is_ok())
    };
    let face = ["Geeza Pro", "Arial", "Noto Sans Arabic"]
        .into_iter()
        .filter_map(|name| db.face(name, "Regular"))
        .find(|face| face.covers('ب') && face.covers('ل') && face.covers('ا') && opentype(face));
    if let Some(face) = &face {
        let path = face.path().map_or_else(|| "bundled font".to_string(), |p| p.display().to_string());
        eprintln!("ASSERTIONS RUN: {test}; Arabic font {} {} ({path})", face.family, face.style);
    } else {
        eprintln!("SKIPPED: {test}; no installed candidate font covers Arabic beh, lam, and alef");
    }
    face
}

fn arabic_style(face: &FontFace) -> CharStyle {
    CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), ..CharStyle::default() }
}

fn assert_same_shaped_glyphs(left: &TextLayout, right: &TextLayout) {
    assert_eq!(left.glyphs.len(), right.glyphs.len());
    for (a, b) in left.glyphs.iter().zip(&right.glyphs) {
        assert_eq!(
            (a.gid, a.byte, a.len, a.font_id, a.advance, a.origin, a.xf, a.rtl),
            (b.gid, b.byte, b.len, b.font_id, b.advance, b.origin, b.xf, b.rtl),
        );
    }
}

fn source_clusters(layout: &TextLayout) -> Vec<(usize, usize)> {
    let mut clusters: Vec<_> = layout.glyphs.iter().map(|glyph| (glyph.byte, glyph.len)).collect();
    clusters.sort_unstable();
    clusters.dedup();
    clusters
}

fn assert_source_coverage(text: &str, layout: &TextLayout) {
    for glyph in &layout.glyphs {
        let end = glyph.byte.checked_add(glyph.len).expect("source cluster end must fit usize");
        assert!(glyph.len > 0 && text.get(glyph.byte..end).is_some(), "invalid UTF-8 source cluster: {glyph:?}");
    }
    let mut covered = 0;
    for (byte, len) in source_clusters(layout) {
        assert_eq!(byte, covered, "source clusters must cover {text:?} without gaps or overlaps");
        covered = byte + len;
    }
    assert_eq!(covered, text.len(), "source clusters must cover all of {text:?}");
}

#[test]
fn hebrew_and_arabic_are_visually_rtl_with_exact_source_clusters() {
    for s in ["שלום", "مرحبا"] {
        let l = text_layout(s);
        assert!(!l.glyphs.is_empty());
        assert!(l.glyphs.iter().all(|g| g.rtl));
        let bytes: Vec<_> = l.glyphs.iter().map(|g| g.byte).collect();
        assert!(bytes.windows(2).all(|w| w[0] >= w[1]), "{s}: {bytes:?}");
        for g in &l.glyphs {
            assert!(s.get(g.byte..g.byte + g.len).is_some(), "{g:?}");
            assert!(g.len <= s.len());
        }
        assert!(caret_position(&l, 0).0.x > caret_position(&l, s.len()).0.x);
    }
}

#[test]
fn mixed_text_preserves_latin_and_number_order() {
    let s = "שלום Rust 123";
    let l = text_layout(s);
    let visible: String = l.glyphs.iter().filter_map(|g| s.get(g.byte..)?.chars().next()).collect();
    assert_eq!(visible, "Rust 123 םולש");
    assert_eq!(s, "שלום Rust 123", "layout must not rewrite source text");
}

/// The characters of `s` in the order a layout of it draws them, left to right, with the bytes
/// `set` given Character Direction `d`.
fn drawn_with_direction(s: &str, set: Range<usize>, d: Option<ParaDirection>) -> String {
    let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
    edit::style_range(&mut t.runs, set.start, set.end, |st| st.char_direction = d);
    let l = layout(FontDb::global(), &t);
    let mut glyphs: Vec<_> = l.glyphs.iter().collect();
    glyphs.sort_by(|a, b| a.origin.x.total_cmp(&b.origin.x));
    glyphs.iter().filter_map(|g| s.get(g.byte..)?.chars().next()).collect()
}

/// Character Direction Left to Right keeps a date written with spaces in its own order inside a
/// right-to-left paragraph, where the bidi algorithm alone sets its numbers right to left.
#[test]
fn left_to_right_characters_keep_a_date_in_order_in_right_to_left_text() {
    let s = "שלום 21 10 2026";
    let date = s.find('2').unwrap_or_default()..s.len();
    assert_eq!(drawn_with_direction(s, date.clone(), None), "2026 10 21 םולש");
    assert_eq!(drawn_with_direction(s, date, Some(ParaDirection::LeftToRight)), "21 10 2026 םולש");
}

/// Character Direction Right to Left sets a Hebrew word and the exclamation mark after it right to
/// left inside a left-to-right paragraph, where the bidi algorithm alone leaves the mark after the
/// word in the paragraph's direction.
#[test]
fn right_to_left_characters_set_a_word_and_its_mark_right_to_left_in_left_to_right_text() {
    let s = "abc שלום! def";
    let word = s.find('ש').unwrap_or_default()..s.find('!').map_or(0, |i| i + 1);
    assert_eq!(drawn_with_direction(s, word.clone(), None), "abc םולש! def");
    assert_eq!(drawn_with_direction(s, word.clone(), Some(ParaDirection::RightToLeft)), "abc !םולש def");
    // Left to Right on the same characters of a left-to-right paragraph draws them as without it.
    assert_eq!(drawn_with_direction(s, word, Some(ParaDirection::LeftToRight)), "abc םולש! def");
}

#[test]
fn rtl_hit_testing_arrows_and_selection_follow_visual_positions() {
    let s = "שלום";
    let l = text_layout(s);
    for g in &l.glyphs {
        let p = Point::new(g.origin.x + g.advance * 0.9, g.origin.y);
        assert_eq!(hit_byte(&l, p), g.byte);
        let p = Point::new(g.origin.x + g.advance * 0.1, g.origin.y);
        assert_eq!(hit_byte(&l, p), g.byte + g.len);
    }
    assert_eq!(caret_horizontal(&l, 0, false), 2);
    assert_eq!(caret_horizontal(&l, 2, true), 0);
    assert!(!selection_quads(&l, 0, s.len()).is_empty());
}

/// Lines of glyphs, one glyph per cluster, each line given in visual order as (byte, len, advance)
/// and starting at x 0.
fn lines_of_clusters(lines: &[&[(usize, usize, f64)]], rtl: bool) -> TextLayout {
    let mut l = TextLayout::default();
    for (li, clusters) in lines.iter().enumerate() {
        let (glyph_start, baseline) = (l.glyphs.len(), li as f64 * 20.0);
        let mut x = 0.0;
        for &(byte, len, advance) in *clusters {
            l.glyphs.push(PositionedGlyph {
                outline: BezPath::new(),
                run: 0,
                byte,
                origin: Point::new(x, baseline),
                advance,
                len,
                angle: 0.0,
                line: li,
                font_id: 0,
                gid: 0,
                xf: Affine::IDENTITY,
                rtl,
                upright: false,
                scale: 1.0,
                image: None,
                colour: None,
                bend: None,
                unturned: Affine::IDENTITY,
                pivot: Point::new(x, baseline),
                pair_rise: 0.0,
                turn_center: Point::new(x, baseline),
                carets: Vec::new(),
                width: advance,
                width_start: 0.0,
                warichu: None,
                warichu_line: 0.0,
                off_path: false,
                path_at: None,
            });
            x += advance;
        }
        l.lines.push(LineInfo {
            rtl,
            para_rtl: rtl,
            baseline,
            x0: 0.0,
            x1: x,
            trailing: 0.0,
            ascent: 10.0,
            descent: 3.0,
            first_baseline: 0.0,
            start: clusters.iter().map(|c| c.0).min().unwrap_or(0),
            end: clusters.iter().map(|c| c.0 + c.1).max().unwrap_or(0),
            glyph_start,
            glyph_end: l.glyphs.len(),
            avail: (0.0, x),
            region: 0,
        });
    }
    l
}

fn arrow_steps(l: &TextLayout, from: usize, right: bool, steps: usize) -> Vec<usize> {
    let mut caret = from;
    (0..steps)
        .map(|_| {
            caret = caret_horizontal(l, caret, right);
            caret
        })
        .collect()
}

#[test]
fn arrows_step_through_both_caret_stops_of_a_cluster_without_advance() {
    // A letter (bytes 0..6), a zero width non-joiner drawn as its own glyph with no advance
    // (6..9) and a letter (9..12): the stops at 6 and 9 share one x.
    let l = lines_of_clusters(&[&[(0, 6, 10.0), (6, 3, 0.0), (9, 3, 10.0)]], false);
    assert_eq!(arrow_steps(&l, 0, true, 4), [6, 9, 12, 12]);
    assert_eq!(arrow_steps(&l, 12, false, 4), [9, 6, 0, 0]);
    // The same clusters right to left: the glyphs run from byte 9 at the left to byte 0 at the right.
    let l = lines_of_clusters(&[&[(9, 3, 10.0), (6, 3, 0.0), (0, 6, 10.0)]], true);
    assert_eq!(arrow_steps(&l, 12, true, 4), [9, 6, 0, 0]);
    assert_eq!(arrow_steps(&l, 0, false, 4), [6, 9, 12, 12]);
}

/// The Left and Right arrows follow a path the way it runs: the caret takes the same stops in type
/// that mixes directions on a path to the right, to the left and up the page as in point type.
#[test]
fn arrows_follow_a_path_the_way_it_runs() {
    let s = "ab שלום cd";
    let point = text_layout(s);
    let steps = s.chars().count();
    let (right, left) = (arrow_steps(&point, 0, true, steps), arrow_steps(&point, s.len(), false, steps));
    assert_eq!((right[0], right[steps - 1], left[steps - 1]), (1, s.len(), 0), "{right:?} {left:?}");
    // The logical start of the Hebrew stands at its right end.
    let hebrew = (3, 11);
    assert!(caret_right_of(&point, hebrew.0, hebrew.1 - 2));
    for (from, to) in [((0.0, 0.0), (400.0, 0.0)), ((400.0, 0.0), (0.0, 0.0)), ((0.0, 400.0), (0.0, 0.0))] {
        let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
        let path = craft_geom::PathData::from_bezpath(&craft_geom::Line::new(from, to).to_path(0.1));
        t.kind = TextKind::OnPath { path, start: 0.0, end: None };
        let l = layout(FontDb::global(), &t);
        assert!(l.on_path && !l.overflow);
        assert_eq!(arrow_steps(&l, 0, true, steps), right, "right, {from:?} to {to:?}");
        assert_eq!(arrow_steps(&l, s.len(), false, steps), left, "left, {from:?} to {to:?}");
        for (a, b) in [(0, 2), (2, 0), (hebrew.0, hebrew.1 - 2), (hebrew.1 - 2, hebrew.0), (1, 1)] {
            assert_eq!(caret_right_of(&l, a, b), caret_right_of(&point, a, b), "{a} and {b}, {from:?} to {to:?}");
        }
    }
    // A glyph that kerning takes back past its own start: the caret after it stands before the one
    // in front of it, on a path as in point type.
    let clusters = [(0, 1, 10.0), (1, 1, -4.0), (2, 1, 10.0)];
    let (point, mut l) = (lines_of_clusters(&[&clusters], false), lines_of_clusters(&[&clusters], false));
    l.on_path = true;
    for l in [&point, &l] {
        assert!(caret_right_of(l, 1, 2) && !caret_right_of(l, 2, 1));
        assert_eq!((arrow_steps(l, 0, true, 3), arrow_steps(l, 3, false, 3)), (vec![2, 1, 3], vec![1, 2, 0]), "on a path: {}", l.on_path);
    }
    // A cluster of two glyphs, the second without an advance, is one step, and a character without an
    // advance is a step of its own, in both directions.
    for (clusters, rtl, right, left) in [
        ([(0, 2, 10.0), (0, 2, 0.0), (2, 1, 0.0), (3, 1, 10.0)], false, [2, 3, 4], [3, 2, 0]),
        ([(3, 1, 10.0), (2, 1, 0.0), (0, 2, 0.0), (0, 2, 10.0)], true, [3, 2, 0], [2, 3, 4]),
    ] {
        let mut l = lines_of_clusters(&[&clusters], rtl);
        l.on_path = true;
        let (start, end) = if rtl { (4, 0) } else { (0, 4) };
        assert_eq!(arrow_steps(&l, start, true, 3), right, "right, right to left: {rtl}");
        assert_eq!(arrow_steps(&l, end, false, 3), left, "left, right to left: {rtl}");
    }
    // Two right-to-left ligatures of 20 that Spacing sets 10 apart: the caret inside the right one is drawn
    // to the left of the front of the left one.
    let mut l = lines_of_clusters(&[&[(2, 2, 20.0), (0, 2, 20.0)]], true);
    l.on_path = true;
    for (g, (at, inner)) in l.glyphs.iter_mut().zip([(-5.0, 3), (5.0, 1)]) {
        (g.path_at, g.carets) = (Some(at), vec![(inner, 0.8)]);
    }
    assert_eq!((arrow_steps(&l, 0, false, 4), arrow_steps(&l, 4, true, 4)), (vec![2, 1, 3, 4], vec![3, 1, 2, 0]));
}

/// Two carets that stand at one place are in the order in which the arrows visit them: that of the bytes in
/// left-to-right type, and the reverse one in right-to-left type.
#[test]
fn carets_at_one_place_are_in_the_order_of_the_arrows() {
    // A cluster without an advance, whose two stops share one x.
    let (ltr, rtl) = ([(0, 2, 10.0), (2, 1, 0.0), (3, 1, 10.0)], [(3, 1, 10.0), (2, 1, 0.0), (0, 2, 10.0)]);
    let (ltr, rtl) = (lines_of_clusters(&[&ltr], false), lines_of_clusters(&[&rtl], true));
    // Right-to-left type on a path whose Spacing draws a wide letter back over the front of a narrow one: both
    // stops count as 25 along the path.
    let mut on_path = lines_of_clusters(&[&[(2, 1, 40.0), (0, 2, 10.0)]], true);
    on_path.on_path = true;
    for (g, at) in on_path.glyphs.iter_mut().zip([-15.0, 6.25]) {
        g.path_at = Some(at);
    }
    for (l, left, right) in [(&ltr, 2, 3), (&rtl, 3, 2), (&on_path, 2, 0)] {
        assert_eq!((caret_horizontal(l, left, true), caret_horizontal(l, right, false)), (right, left), "{left} and {right}: the arrows");
        assert!(caret_right_of(l, right, left) && !caret_right_of(l, left, right), "{left} and {right}");
    }
}

/// Of two carets on different lines, the one that the Right arrow comes to later is further right, wherever the
/// two stand on their lines. Between paragraphs of opposite directions, it is the one drawn further right.
#[test]
fn carets_on_two_lines_are_in_the_order_of_the_arrows() {
    let (ltr, rtl) = (
        lines_of_clusters(&[&[(0, 1, 10.0), (1, 1, 10.0)], &[(2, 1, 10.0), (3, 1, 10.0)]], false),
        lines_of_clusters(&[&[(1, 1, 10.0), (0, 1, 10.0)], &[(3, 1, 10.0), (2, 1, 10.0)]], true),
    );
    assert_eq!((arrow_steps(&ltr, 0, true, 4), arrow_steps(&rtl, 0, false, 4)), (vec![1, 2, 3, 4], vec![1, 2, 3, 4]));
    for (first, second) in [(0, 2), (0, 3), (1, 2), (1, 3), (1, 4)] {
        assert!(caret_right_of(&ltr, second, first) && !caret_right_of(&ltr, first, second), "left to right, {first} and {second}");
        assert!(caret_right_of(&rtl, first, second) && !caret_right_of(&rtl, second, first), "right to left, {first} and {second}");
    }
    // Both lines start at the anchor point of the type: the Hebrew one runs to the left from there, and the other one
    // to the right.
    for (s, left, right) in [("שלום\nab", 8, 9), ("ab\nשלום", 3, 2), ("שלום\nab", 0, 9)] {
        let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
        t.para.justify = vectorcraft_doc::Justify::Auto;
        let l = layout(FontDb::global(), &t);
        assert_ne!(l.lines[0].rtl, l.lines[1].rtl, "{s:?}");
        assert!(caret_right_of(&l, right, left) && !caret_right_of(&l, left, right), "{s:?}, {left} and {right}");
    }
}

#[test]
fn arrows_keep_to_their_line_where_a_wrapped_line_starts_at_the_same_x() {
    // A soft wrap at byte 2: the end of the first line is the start of the second, at the same x
    // as the start of the first.
    let l = lines_of_clusters(&[&[(0, 1, 10.0), (1, 1, 10.0)], &[(2, 1, 10.0), (3, 1, 10.0)]], false);
    assert_eq!(arrow_steps(&l, 0, true, 4), [1, 2, 3, 4]);
    assert_eq!(caret_horizontal(&l, 1, false), 0);
}

#[test]
fn wrapping_retains_logical_line_ranges_and_reorders_each_line() {
    let s = "שלום עולם שלום עולם שלום עולם";
    let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
    t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 55.0, 400.0).to_path(0.1)) };
    let l = layout(FontDb::global(), &t);
    assert!(l.lines.len() > 1);
    assert!(!l.overflow);
    for line in &l.lines {
        assert!(s.get(line.start..line.end).is_some());
        for g in &l.glyphs[line.glyph_start..line.glyph_end] {
            assert!(g.byte >= line.start && g.byte + g.len <= line.end);
        }
    }
}

#[test]
fn paragraph_direction_is_independent_and_neutrals_do_not_force_ltr() {
    let l = text_layout("123 שלום\nEnglish\nمرحبا");
    assert!(l.glyphs.iter().any(|g| g.line == 0 && g.rtl));
    assert!(l.glyphs.iter().filter(|g| g.line == 1).all(|g| !g.rtl));
    assert!(l.glyphs.iter().filter(|g| g.line == 2).all(|g| g.rtl));
}

#[test]
fn hebrew_marks_stay_with_base_clusters() {
    let s = "שָׁלוֹם";
    if FontDb::global().face_covering('ש').is_none_or(|face| !['ל', 'ו', 'ם'].into_iter().all(|c| face.covers(c))) {
        eprintln!("SKIPPED: hebrew_marks_stay_with_base_clusters; no installed font covers Hebrew shin, lamed, vav and final mem");
        return;
    }
    let l = text_layout(s);
    // Each glyph's source starts at one of the four letters, never at a point after one.
    let starts: std::collections::BTreeSet<usize> = l.glyphs.iter().map(|g| g.byte).collect();
    assert_eq!(starts, [0, 6, 8, 12].into(), "{:?}", l.glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>());
    assert_source_coverage(s, &l);
    // test-lint: allow all-unguarded the glyphs start at the 4 letters asserted above
    assert!(l.glyphs.iter().all(|g| g.rtl));
}

#[test]
fn arabic_contextual_forms_and_lam_alef_use_the_shaper() {
    let db = FontDb::global();
    // Installed fonts are optional; no proprietary or test font is copied into the repo.
    let Some(face) = arabic_test_face("arabic_contextual_forms_and_lam_alef_use_the_shaper") else { return };
    let st = arabic_style(&face);
    let pair = "لا";
    let lam_alef = layout(db, &TextObject::point(Point::ZERO, pair, st.clone()));
    // Fonts may use a ligature or separate contextual lam/alef glyphs, with component marks.
    assert_source_coverage(pair, &lam_alef);
    for glyph in &lam_alef.glyphs {
        assert!(glyph.rtl, "lam-alef must be RTL: {glyph:?}");
        assert_eq!(glyph.font_id, face.id());
        assert_ne!(glyph.gid, 0, "lam-alef must not use a missing glyph");
        let source = pair.get(glyph.byte..glyph.byte + glyph.len).expect("validated UTF-8 source cluster");
        assert!(source.chars().all(|c| glyph.gid != face.glyph_for(c)), "lam-alef must use contextual glyphs rather than nominal glyphs: {glyph:?}");
    }

    for s in ["سلام", "שלום سلام"] {
        let l = layout(db, &TextObject::point(Point::ZERO, s, st.clone()));
        let arabic: Vec<_> = l.glyphs.iter().filter(|g| s.get(g.byte..).is_some_and(|t| t.starts_with(['س', 'ل', 'ا', 'م']))).collect();
        assert!(
            arabic.iter().any(|g| s.get(g.byte..).and_then(|t| t.chars().next()).is_some_and(|c| g.gid != face.glyph_for(c))),
            "Arabic must use contextual forms: {s}"
        );
        assert!(arabic.iter().all(|g| g.rtl));
    }
}

#[test]
fn identical_style_arabic_run_splits_keep_joining_and_source_attribution() {
    let db = FontDb::global();
    let Some(face) = arabic_test_face("identical_style_arabic_run_splits_keep_joining_and_source_attribution") else { return };
    let style = arabic_style(&face);
    let text = "بب";

    let mut single = TextObject::point(Point::ZERO, text, style.clone());
    single.runs = vec![TextRun { text: text.to_string(), style: style.clone(), inline: None }];
    let mut split = TextObject::point(Point::ZERO, text, style.clone());
    split.runs = vec![TextRun { text: "ب".into(), style: style.clone(), inline: None }, TextRun { text: "ب".into(), style, inline: None }];

    let single = layout(db, &single);
    let split = layout(db, &split);
    assert!(single.glyphs.iter().any(|glyph| glyph.gid != face.glyph_for('ب')), "single run must exercise contextual beh forms");
    assert_same_shaped_glyphs(&single, &split);
    let beh_len = "ب".len();
    assert_eq!(source_clusters(&split), [(0, beh_len), (beh_len, beh_len)], "beh-beh should remain two source clusters");
    for glyph in &single.glyphs {
        assert_eq!(glyph.run, 0);
    }
    // Every component, including zero-advance dots, belongs to its original source run.
    for glyph in &split.glyphs {
        let expected_run = usize::from(glyph.byte >= beh_len);
        assert_eq!(
            (glyph.run, glyph.byte, glyph.len),
            (expected_run, expected_run * beh_len, beh_len),
            "source byte {} belongs to run {expected_run}",
            glyph.byte
        );
    }
}

#[test]
fn different_style_arabic_boundary_receives_joining_context() {
    let db = FontDb::global();
    let Some(face) = arabic_test_face("different_style_arabic_boundary_receives_joining_context") else { return };
    let style = arabic_style(&face);
    let text = "بب";
    let joined = layout(db, &TextObject::point(Point::ZERO, text, style.clone()));
    assert!(joined.glyphs.iter().any(|glyph| glyph.gid != face.glyph_for('ب')), "reference must use contextual beh forms");

    let mut split = TextObject::point(Point::ZERO, text, style.clone());
    split.runs = vec![
        TextRun { text: "ب".into(), style: style.clone(), inline: None },
        TextRun { text: "ب".into(), style: CharStyle { size: style.size * 1.5, ..style }, inline: None },
    ];
    let split = layout(db, &split);
    let beh_len = "ب".len();
    let expected_clusters = [(0, beh_len), (beh_len, beh_len)];
    assert_eq!(source_clusters(&joined), expected_clusters);
    assert_eq!(source_clusters(&split), expected_clusters);
    assert!(joined.glyphs.iter().all(|glyph| glyph.rtl));
    // Compare the full component sequence; a first match by byte can hide or reuse a dot.
    assert_eq!(split.glyphs.len(), joined.glyphs.len(), "style boundary must retain every component glyph");
    for (glyph, actual) in joined.glyphs.iter().zip(&split.glyphs) {
        assert_eq!(actual.gid, glyph.gid, "joining form changed at style boundary for byte {}", glyph.byte);
        assert_eq!(actual.byte, glyph.byte);
        assert_eq!(actual.len, glyph.len);
        assert_eq!(actual.font_id, glyph.font_id);
        assert_eq!(actual.rtl, glyph.rtl);
        assert_eq!(glyph.run, 0);
        assert_eq!(
            (actual.run, actual.byte, actual.len),
            (usize::from(glyph.byte >= beh_len), glyph.byte, beh_len),
            "every component must retain its source run and cluster"
        );
    }
}

#[test]
fn a_change_of_paint_in_a_mixed_direction_line_moves_no_glyph() {
    let db = FontDb::global();
    let text = "AVAV سلام AVAV";
    if db.face_covering('س').is_none_or(|face| !face.covers('ل')) {
        eprintln!("SKIPPED: a_change_of_paint_in_a_mixed_direction_line_moves_no_glyph; no font covers Arabic seen and lam");
        return;
    }
    let plain = layout(db, &TextObject::point(Point::ZERO, text, CharStyle::default()));
    assert!(plain.glyphs.iter().any(|g| g.rtl) && plain.glyphs.iter().any(|g| !g.rtl), "{plain:?}");
    let seen = text.find('س').unwrap_or_default();
    let mut restyled = TextObject::point(Point::ZERO, text, CharStyle::default());
    for byte in [1, seen] {
        let end = byte + text[byte..].chars().next().map_or(1, char::len_utf8);
        edit::style_range(&mut restyled.runs, byte, end, |s| s.fill = Default::default());
    }
    assert_eq!(restyled.runs.len(), 5);
    let restyled_layout = layout(db, &restyled);
    assert_same_shaped_glyphs(&plain, &restyled_layout);
    for glyph in &restyled_layout.glyphs {
        let run_ends = restyled.runs.iter().scan(0, |end, r| {
            *end += r.text.len();
            Some(*end)
        });
        let expected = run_ends.take_while(|end| *end <= glyph.byte).count();
        assert_eq!(glyph.run, expected, "glyph {glyph:?}");
    }
}

#[test]
fn shape_range_handles_empty_runs_and_selected_utf8_subranges() {
    let db = FontDb::global();
    let style = CharStyle::default();
    let text = "Aب";
    let runs = [(0..text.len(), &style)];
    let mut glyphs = Vec::new();

    shape::shape_range(db, text, 0..0, &runs, &[], &OtFeatures::default(), &[], &mut glyphs);
    shape::shape_range(db, text, 0..text.len(), &[], &[], &OtFeatures::default(), &[], &mut glyphs);
    shape::shape_range(db, text, 1..2, &runs, &[], &OtFeatures::default(), &[], &mut glyphs);
    assert!(glyphs.is_empty());

    shape::shape_range(db, text, 1..text.len(), &runs, &[], &OtFeatures::default(), &[], &mut glyphs);
    assert!(!glyphs.is_empty());
    assert!(glyphs.iter().all(|g| (1..text.len()).contains(&g.byte)));
}

#[test]
fn bidi_isolates_numbers_and_brackets_keep_valid_clusters() {
    for s in ["שלום (123)", "مرحبا (Rust 42)", "English \u{2067}שלום 123\u{2069} end"] {
        let l = text_layout(s);
        for g in &l.glyphs {
            assert!(s.get(g.byte..g.byte + g.len).is_some());
        }
        // Every character but the isolate marks is drawn by a glyph whose source holds it.
        for (i, c) in s.char_indices().filter(|&(_, c)| !matches!(c, '\u{2067}' | '\u{2069}')) {
            assert!(l.glyphs.iter().any(|g| (g.byte..g.byte + g.len).contains(&i)), "{s}: {c:?} at {i} has no glyph");
        }
        assert!(!selection_quads(&l, 0, s.len()).is_empty());
    }
}

#[test]
fn right_aligned_wrapped_rtl_keeps_trailing_spaces_outside_content() {
    let mut t = TextObject::point(Point::ZERO, "שלום עולם שלום עולם שלום עולם", CharStyle::default());
    t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 80.0, 400.0).to_path(0.1)) };
    t.para.justify = vectorcraft_doc::Justify::Right;
    let l = layout(FontDb::global(), &t);
    assert!(l.lines.len() > 1);
    for line in &l.lines {
        assert!((line.x1 - 80.0).abs() < 1e-6, "{line:?}");
    }
}

#[test]
fn visual_arrows_cross_rtl_paragraph_boundaries() {
    let l = text_layout("שלום\nעולם");
    assert_eq!(l.lines.len(), 2);
    assert!(l.lines.iter().all(|l| l.rtl));
    assert_eq!(caret_horizontal(&l, 8, false), 9);
    assert_eq!(caret_horizontal(&l, 9, true), 8);
}

#[test]
fn automatic_alignment_follows_each_paragraph_and_explicit_choices_win() {
    let db = FontDb::global();
    for s in ["שלום", "مرحبا", "123 שלום"] {
        let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
        t.para.justify = vectorcraft_doc::Justify::Auto;
        let l = layout(db, &t);
        assert!((l.lines[0].x1).abs() < 1e-6, "RTL point type grows left from its anchor: {s}");
        t.kind = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 200.0, 200.0).to_path(0.1)) };
        let l = layout(db, &t);
        assert!((l.lines[0].x1 - 200.0).abs() < 1e-6);
        t.para.justify = vectorcraft_doc::Justify::Left;
        assert_eq!(layout(db, &t).lines[0].x0, 0.0, "explicit left alignment is preserved");
        t.para.justify = vectorcraft_doc::Justify::Center;
        let l = layout(db, &t);
        assert!((l.lines[0].x0 + l.lines[0].x1 - 200.0).abs() < 1e-6);
    }
    let mut t = TextObject::point(Point::ZERO, "English\nשלום\nمرحبا\nEnglish again", CharStyle::default());
    t.para.justify = vectorcraft_doc::Justify::Auto;
    let l = layout(db, &t);
    assert_eq!(l.lines[0].x0, 0.0);
    assert!(l.lines[1].x0 < 0.0 && l.lines[1].x1.abs() < 1e-6);
    assert!(l.lines[2].x0 < 0.0 && l.lines[2].x1.abs() < 1e-6);
    assert_eq!(l.lines[3].x0, 0.0);
}

/// Paragraph Direction set on the text wins over its first strong character: English set right to
/// left keeps its words but ends at the start of its line (Auto alignment: the right), its full
/// stop on the left; Hebrew set left to right starts on the left.
#[test]
fn paragraph_direction_overrides_the_first_strong_character() {
    use vectorcraft_doc::{Justify, ParaDirection};
    let db = FontDb::global();
    let order = |s: &str, direction| {
        let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
        (t.para.justify, t.para.direction) = (Justify::Auto, direction);
        let l = layout(db, &t);
        let visible: String = l.glyphs.iter().filter_map(|g| s.get(g.byte..)?.chars().next()).collect();
        (visible, l.lines[0].rtl, l.lines[0].x1)
    };
    let (visible, rtl, x1) = order("Hello.", Some(ParaDirection::RightToLeft));
    assert_eq!((visible.as_str(), rtl), (".Hello", true));
    assert!(x1.abs() < 1e-6, "aligned to the right of the anchor: {x1}");
    assert_eq!(order("Hello.", None).0, "Hello.");
    assert!(!order("Hello.", None).1);
    assert_eq!(order("שלום abc", None).0, "abc םולש", "a Hebrew paragraph starts on the right");
    let (visible, rtl, _) = order("שלום abc", Some(ParaDirection::LeftToRight));
    assert_eq!((visible.as_str(), rtl), ("םולש abc", false), "set left to right, the Hebrew word comes first on the left");
    assert!(crate::paragraph_is_rtl("123 שלום", None) && !crate::paragraph_is_rtl("123 שלום", Some(ParaDirection::LeftToRight)));
}

/// Plain left-to-right text skips the bidi algorithm: nothing is marked right to left.
#[test]
fn left_to_right_text_is_untouched() {
    let l = text_layout("Plain text, 123 (and more).");
    assert_eq!((l.glyphs.len(), l.lines.len()), ("Plain text, 123 (and more).".len(), 1));
    assert!(l.glyphs.iter().all(|g| !g.rtl) && l.lines.iter().all(|l| !l.rtl));
    let bytes: Vec<_> = l.glyphs.iter().map(|g| g.byte).collect();
    assert!(bytes.windows(2).all(|w| w[0] < w[1]));
}

/// Text drawn in visual order (from a PDF) comes back in logical order, with the direction that
/// shows it as it was drawn; left-to-right text is left alone.
#[test]
fn visual_text_comes_back_in_logical_order() {
    let logical = |visual: &str| {
        let (order, rtl) = logical_order(visual)?;
        let chars: Vec<char> = visual.chars().collect();
        Some((order.iter().filter_map(|&i| chars.get(i)).collect::<String>(), rtl))
    };
    assert_eq!(logical("םולש"), Some(("שלום".to_string(), true)));
    assert_eq!(logical("123 םולש"), Some(("שלום 123".to_string(), true)));
    assert_eq!(logical("abc םולש"), Some(("abc שלום".to_string(), false)));
    assert_eq!(logical("plain text"), None);
    // Laid out with that direction, the logical text shows as drawn.
    for visual in ["123 םולש", "abc םולש"] {
        let (text, rtl) = logical(visual).unwrap();
        let mut t = TextObject::point(Point::ZERO, &text, CharStyle::default());
        t.para.direction = Some(if rtl { vectorcraft_doc::ParaDirection::RightToLeft } else { vectorcraft_doc::ParaDirection::LeftToRight });
        let l = layout(FontDb::global(), &t);
        let shown: String = l.glyphs.iter().filter_map(|g| text.get(g.byte..)?.chars().next()).collect();
        assert_eq!(shown, visual);
    }
}

/// A line that starts with left-to-right text on the left and ends with right-to-left text on the right is
/// read in the direction of most of its letters, and is drawn the same in either.
#[test]
fn a_line_that_reads_either_way_takes_the_direction_of_most_of_its_letters() {
    let read = |visual: &str| {
        let chars: Vec<String> = visual.chars().map(String::from).collect();
        let read = reading_order(&chars)?;
        Some((read.order.iter().filter_map(|&i| chars.get(i)).map(String::as_str).collect::<String>(), read.right_to_left))
    };
    assert_eq!(read("PDF םלוע םולש"), Some(("שלום עולם PDF".to_string(), true)));
    assert_eq!(read("Hello םולש"), Some(("Hello שלום".to_string(), false)));
    assert_eq!(read("abc םולש def"), Some(("abc שלום def".to_string(), false)), "only one direction reads so");
    assert_eq!(read("1 ID םלוע םולש"), Some(("1 ID שלום עולם".to_string(), false)), "right to left, the 1 would go after the letters");
    assert_eq!(read("Hello םולש 12"), Some(("12 שלום Hello".to_string(), true)), "left to right, the 12 would go before the letters");
    assert_eq!(read("plain text"), None);
    let drawn = |text: &str, direction| drawn_order(text, Some(direction)).iter().filter_map(|&i| text.chars().nth(i)).collect::<String>();
    assert_eq!(drawn("שלום עולם PDF", ParaDirection::RightToLeft), "PDF םלוע םולש");
    assert_eq!(reading_order(&["a", "(", "ב"]).map(|read| read.turned), Some(vec![false, false, true]));
    let whole = reading_order(&["PDF", " ", "שלום עולם"]).map(|read| (read.order, read.right_to_left));
    assert_eq!(whole, Some((vec![2, 1, 0], true)), "a unit moves whole, and all its letters count");
    let spaced = reading_order(&["PDF ", "שלום עולם"]).map(|read| (read.order, read.right_to_left));
    assert_eq!(spaced, Some((vec![0, 1], false)), "right to left, the space would go before the word");
}

/// The first bracket is typed as its mirror in a right-to-left line, so it makes no pair with the second one,
/// and the line needs no other direction than that of its first letter.
#[test]
fn a_line_is_compared_with_its_brackets_as_they_are_typed() {
    let read = reading_order(&["א", "A", ")", "A", "("]).unwrap();
    assert_eq!((read.order, read.right_to_left), (vec![4, 1, 2, 3, 0], true));
    assert_eq!(read.turned, [true, false, false, false, true]);
}

#[test]
fn the_first_strong_character_tells_how_a_unit_orders() {
    for (text, told) in [("(ab ש)", Some('a')), ("12 ש", Some('ש')), (" 12", Some('1')), ("--", Some('-')), ("\u{2029}", Some(' ')), ("", None)] {
        assert_eq!(direction_char(text), told, "{text:?}");
    }
}

/// The font draws beh with a glyph for each position: isolated b, initial B, medial v and final V of Source
/// Sans 3.
#[test]
fn letter_forms_are_those_of_every_position() {
    let bytes = crate::test_fonts::joining_alternates_font().unwrap();
    let db = FontDb::global();
    db.add_font(bytes);
    let face = db.face(crate::test_fonts::JOINING_ALTERNATES_FAMILY, "Regular").unwrap();
    let latin = db.face("Source Sans 3", "Regular").unwrap();
    let mut forms = letter_forms(&face, crate::test_fonts::JOINING_LETTERS[0]);
    let mut expected = ['b', 'B', 'v', 'V'].map(|c| latin.glyph_for(c)).to_vec();
    forms.sort_unstable();
    expected.sort_unstable();
    assert_eq!(forms, expected);
    assert_eq!(letter_forms(&latin, 'b'), [latin.glyph_for('b')]);
    assert!(letter_forms(&latin, '\u{0628}').is_empty(), "the font lacks it");
    assert!(joins_letters('\u{0628}') && !joins_letters('ש') && !joins_letters('b'));
}

/// Either character of a pair gives the other one.
#[test]
fn both_characters_of_a_mirrored_pair_give_the_other() {
    for (first, second) in [('(', ')'), ('«', '»'), ('≤', '≥'), ('≪', '≫'), ('∈', '∋'), ('⊂', '⊃'), ('⟨', '⟩'), ('∼', '∽'), ('（', '）')]
    {
        assert_eq!((crate::mirrored_char(first), crate::mirrored_char(second)), (Some(second), Some(first)));
    }
    assert_eq!(crate::mirrored_char('A'), None);
}

/// Set right to left, a bracket is drawn with the glyph of the one that mirrors it, so a font that has only
/// that one draws it. Set left to right, it takes another font. The characters a font is said to lack follow
/// the same rule.
#[test]
fn a_font_with_the_mirrored_bracket_draws_right_to_left_brackets() {
    let db = FontDb::with_font_dirs(vec![]);
    let font = crate::test_fonts::remapped_source_sans("One Bracket", "OneBracket-Regular", &[('א', 'A'), ('a', 'a'), ('(', '(')]).unwrap();
    assert_eq!(db.add_font(font), 1);
    let face = db.face("One Bracket", "Regular").unwrap();
    let set = |text: &str, composer| {
        let style = CharStyle { font_family: "One Bracket".into(), font_style: "Regular".into(), ..CharStyle::default() };
        let mut object = TextObject::point(Point::ZERO, text, style);
        object.para.composer = composer;
        object
    };
    let bracket = |text: &str, composer| {
        let laid = layout(&db, &set(text, composer));
        let at = text.find(')').unwrap();
        laid.glyphs.iter().find(|g| g.byte == at).map(|g| (g.font_id, g.gid)).unwrap()
    };
    assert_eq!(bracket("א)", Composer::EveryLine), (face.id(), face.glyph_for('(')));
    assert_ne!(bracket("a)", Composer::EveryLine).0, face.id());
    assert_ne!(bracket("א)", Composer::StandardEveryLine).0, face.id());
    let lacking = |text: &str, composer| undrawn_in_text(&set(text, composer), |st| db.style_face(st));
    assert_eq!(lacking("א)", Composer::EveryLine), Vec::<char>::new());
    assert_eq!(lacking("a)", Composer::EveryLine), [')']);
    assert_eq!(lacking("א)", Composer::StandardEveryLine), [')']);
    assert_eq!(lacking("א]", Composer::EveryLine), [']'], "the font has neither bracket of the pair");
}

/// The brackets drawn as the one that mirrors them are found with the direction of each paragraph and the
/// Character Direction of each run. Type on a path takes the direction of its first paragraph throughout.
#[test]
fn mirrored_bytes_follow_paragraph_and_character_directions() {
    use vectorcraft_doc::ParaStyle;
    let mirrored = |t: &TextObject| {
        let bytes = MirroredBytes::of(t);
        t.plain_text().char_indices().filter(|&(at, c)| c == ')' && bytes.holds(at)).map(|(at, _)| at).collect::<Vec<_>>()
    };
    let point = |text: &str| TextObject::point(Point::ZERO, text, CharStyle::default());
    assert_eq!(mirrored(&point("a)")), Vec::<usize>::new());
    // Alef takes two bytes. The bracket of the first line stays left to right.
    assert_eq!(mirrored(&point("a)\nא)\nb)")), [5]);
    let mut turned = point("a)\na)");
    let rtl = ParaStyle { direction: Some(ParaDirection::RightToLeft), ..turned.para.clone() };
    turned.set_paragraph_styles(vec![turned.para.clone(), rtl]);
    assert_eq!(mirrored(&turned), [4]);
    let mut line = BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((400.0, 0.0));
    turned.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    assert_eq!(mirrored(&turned), Vec::<usize>::new());
    let mut set_apart = point("a)");
    set_apart.runs.push(TextRun::new(")", CharStyle { char_direction: Some(ParaDirection::RightToLeft), ..CharStyle::default() }));
    assert_eq!(mirrored(&set_apart), [2]);
}

/// Paragraph Direction is a paragraph attribute: in one text object a right-to-left paragraph
/// reads and aligns (Auto) right to left while the next, left to right, starts on the left.
#[test]
fn paragraph_direction_is_per_paragraph() {
    use vectorcraft_doc::{Justify, ParaDirection, ParaStyle};
    let s = "Hello.\nHello.";
    let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
    let dir = |direction| ParaStyle { justify: Justify::Auto, direction, ..ParaStyle::default() };
    t.set_paragraph_styles(vec![dir(Some(ParaDirection::RightToLeft)), dir(Some(ParaDirection::LeftToRight))]);
    assert_eq!(t.paras.len(), 2, "stored per paragraph");
    let l = layout(FontDb::global(), &t);
    assert_eq!(l.lines.len(), 2);
    let shown = |line: &crate::LineInfo| -> String {
        let mut gs: Vec<_> = l.glyphs.iter().filter(|g| g.byte >= line.start && g.byte < line.end).collect();
        gs.sort_by(|a, b| a.origin.x.total_cmp(&b.origin.x));
        gs.iter().filter_map(|g| s.get(g.byte..)?.chars().next()).filter(|c| *c != '\n').collect()
    };
    assert!(l.lines[0].rtl && !l.lines[1].rtl);
    assert_eq!(shown(&l.lines[0]), ".Hello", "the first paragraph runs right to left");
    assert_eq!(shown(&l.lines[1]), "Hello.", "the second runs left to right");
    assert!(l.lines[0].x1.abs() < 1e-6, "Auto aligns the right-to-left paragraph right: {}", l.lines[0].x1);
    assert!(l.lines[1].x0.abs() < 1e-6, "…and the left-to-right one left: {}", l.lines[1].x0);
}

/// A line of vertical type reads down the column (`rtl` false) and still tells that its paragraph
/// runs right to left, in point type, area type and type on a path, one without a length included.
#[test]
fn vertical_lines_tell_their_paragraphs_direction() {
    let on_path = |to: f64| {
        let mut line = BezPath::new();
        line.move_to((0.0, 0.0));
        line.line_to((to, 0.0));
        TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None }
    };
    let area = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 200.0, 200.0).to_path(0.1)) };
    for (case, kind) in [("point", TextKind::Point), ("area", area), ("path", on_path(300.0)), ("path without a length", on_path(0.0))] {
        for (vertical, direction) in [(true, ParaDirection::RightToLeft), (true, ParaDirection::LeftToRight), (false, ParaDirection::RightToLeft)] {
            let mut t = TextObject::point(Point::ZERO, "Wave", CharStyle::default());
            (t.kind, t.vertical, t.para.direction) = (kind.clone(), vertical, Some(direction));
            let l = layout(FontDb::global(), &t);
            let right_to_left = direction == ParaDirection::RightToLeft;
            let told: Vec<_> = l.lines.iter().map(|line| (line.para_rtl, line.rtl)).collect();
            assert_eq!(told, [(right_to_left, right_to_left && !vertical)], "{case}, vertical {vertical}, {direction:?}");
        }
    }
}

/// An empty paragraph runs in the direction set for it, so its caret is where the text typed in it
/// is going to start: in point type, area type and type on a path.
#[test]
fn an_empty_paragraph_runs_in_its_set_direction() {
    use vectorcraft_doc::Justify;
    let area = TextKind::Area { frame: craft_geom::PathData::from_bezpath(&Rect::new(0.0, 0.0, 200.0, 200.0).to_path(0.1)) };
    let mut line = BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((300.0, 0.0));
    let path = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    for (case, kind, end) in [("point", TextKind::Point, 0.0), ("area", area, 200.0), ("path", path, 300.0)] {
        for vertical in [false, true] {
            for (direction, right_to_left) in [(Some(ParaDirection::RightToLeft), true), (Some(ParaDirection::LeftToRight), false), (None, false)] {
                let mut t = TextObject::point(Point::ZERO, "", CharStyle::default());
                (t.kind, t.vertical, t.para.direction, t.para.justify) = (kind.clone(), vertical, direction, Justify::Auto);
                let l = layout(FontDb::global(), &t);
                let told: Vec<_> = l.lines.iter().map(|line| (line.para_rtl, line.rtl)).collect();
                assert_eq!(told, [(right_to_left, right_to_left && !vertical)], "{case}, vertical {vertical}, {direction:?}");
                if !vertical {
                    let x = if right_to_left { end } else { 0.0 };
                    assert!((l.lines[0].x0 - x).abs() < 1e-6, "{case}, {direction:?}: the empty line is at {}", l.lines[0].x0);
                }
            }
        }
    }
    assert!(crate::paragraph_is_rtl("", Some(ParaDirection::RightToLeft)));
    assert!(!crate::paragraph_is_rtl("", Some(ParaDirection::LeftToRight)) && !crate::paragraph_is_rtl("", None));
}

#[test]
fn craft_arabic_fonts_load_and_noto_sans_arabic_is_the_arabic_fallback() {
    let arabic: Vec<_> = crate::CRAFT_FONTS.iter().filter(|f| f.scripts.contains(&"Arab")).collect();
    if arabic.is_empty() {
        eprintln!("skipping: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout)");
        return;
    }
    let db = FontDb::with_font_dirs(vec![]);
    for f in &arabic {
        assert!(db.has_family(f.family), "{} {} isn't loaded", f.family, f.style);
    }
    let beh = db.face_covering('ب').expect("some face covers U+0628");
    assert_eq!(beh.family, "Noto Sans Arabic");
    // Latin still falls back to a bundled face, not to one of the Arabic families.
    let a = db.face_covering('a').expect("some face covers 'a'");
    assert!(!arabic.iter().any(|f| f.family == a.family), "Latin now falls back to {}", a.family);
}

/// Digits (Character panel menu): the style's numeral system draws every digit, whatever was
/// typed, while the text and its clusters stay as typed. Needs an installed font with the
/// Arabic-Indic digits.
#[test]
fn digits_draw_every_digit_in_the_styles_numeral_system() {
    use vectorcraft_doc::Digits;
    let db = FontDb::global();
    let Some(face) = ["Arial", "Noto Sans Arabic", "Geeza Pro", "Segoe UI", "DejaVu Sans"]
        .into_iter()
        .filter_map(|name| db.face(name, "Regular"))
        .find(|face| face.covers('3') && face.covers('٣') && face.covers('۳'))
    else {
        eprintln!("SKIPPED: digits_draw_every_digit_in_the_styles_numeral_system; no installed font covers 3, ٣ and ۳");
        return;
    };
    eprintln!("ASSERTIONS RUN: digits_draw_every_digit_in_the_styles_numeral_system; {} {}", face.family, face.style);
    let st = |digits: Digits| CharStyle { digits, ..arabic_style(&face) };
    let lay = |s: &str, digits: Digits| layout(db, &TextObject::point(Point::ZERO, s, st(digits)));
    let gids = |l: &TextLayout| l.glyphs.iter().map(|g| (g.gid, g.font_id)).collect::<Vec<_>>();
    let clusters = |l: &TextLayout| l.glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>();
    // Typed Western, drawn Arabic-Indic (Hindi) or Eastern Arabic-Indic (Farsi): the glyphs of
    // the typed Arabic-Indic digits, on the typed text's clusters.
    let typed = lay("page 3", Digits::Default);
    let hindi = lay("page 3", Digits::Hindi);
    assert_eq!(gids(&hindi), gids(&lay("page ٣", Digits::Default)));
    assert_ne!(gids(&hindi), gids(&typed));
    assert_eq!(clusters(&hindi), clusters(&typed));
    assert_eq!(gids(&lay("page 3", Digits::Farsi)), gids(&lay("page ۳", Digits::Default)));
    // Typed Arabic-Indic, drawn Western (Arabic): the Western glyphs on the 2-byte clusters.
    let arabic = lay("صفحة ٣", Digits::Arabic);
    assert_eq!(gids(&arabic), gids(&lay("صفحة 3", Digits::Default)));
    assert_eq!(clusters(&arabic), clusters(&lay("صفحة ٣", Digits::Default)));
    // Default leaves each digit as typed.
    assert_ne!(gids(&lay("3 ٣ ۳", Digits::Default)), gids(&lay("3 ٣ ۳", Digits::Hindi)));
}

/// The Indic digits (#4942): typed Western digits are drawn with the glyphs of the script's own
/// digits, on the typed text's clusters. A font lacking them still lays the text out, in the
/// fallback face that has them or as missing glyphs, with the clusters as typed. Each script
/// needs an installed font with its digits; one without is skipped.
#[test]
fn indic_digits_draw_the_scripts_own_digits() {
    use vectorcraft_doc::Digits;
    let indic = [
        (Digits::Devanagari, '३'),
        (Digits::Bengali, '৩'),
        (Digits::Gurmukhi, '੩'),
        (Digits::Gujarati, '૩'),
        (Digits::Odia, '୩'),
        (Digits::Tamil, '௩'),
        (Digits::Telugu, '౩'),
        (Digits::Kannada, '೩'),
        (Digits::Malayalam, '൩'),
    ];
    let clusters = |l: &TextLayout| l.glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>();
    let gids = |l: &TextLayout| l.glyphs.iter().map(|g| (g.gid, g.font_id)).collect::<Vec<_>>();
    // Bundled fonts only: the digits may have no face at all, and nothing panics.
    let bundled = FontDb::with_font_dirs(vec![]);
    for (d, _) in indic {
        let lay = |s: &str, digits: Digits| layout(&bundled, &TextObject::point(Point::ZERO, s, CharStyle { digits, ..CharStyle::default() }));
        assert_eq!(clusters(&lay("page 30", d)), clusters(&lay("page 30", Digits::Default)), "{d:?}");
    }
    let db = FontDb::global();
    for (d, three) in indic {
        let Some(face) = db.face_covering(three) else {
            eprintln!("SKIPPED: indic_digits_draw_the_scripts_own_digits for {d:?}; no installed font covers {three}");
            continue;
        };
        eprintln!("ASSERTIONS RUN: indic_digits_draw_the_scripts_own_digits for {d:?}; {} {}", face.family, face.style);
        let st = |digits: Digits| CharStyle { digits, ..arabic_style(&face) };
        let lay = |s: &str, digits: Digits| layout(db, &TextObject::point(Point::ZERO, s, st(digits)));
        let drawn = lay("3", d);
        assert_eq!(gids(&drawn), gids(&lay(&three.to_string(), Digits::Default)), "{d:?}");
        assert_eq!(clusters(&drawn), clusters(&lay("3", Digits::Default)), "{d:?}");
    }
}

/// Right-to-left type on a path that overflows shows the start of its text, as a line of area
/// type does, not whatever comes first in visual order.
#[test]
fn overflowing_rtl_type_on_a_path_keeps_the_start_of_its_text() {
    let s = "שלום עולם ".repeat(8);
    let mut t = TextObject::point(Point::ZERO, &s, CharStyle::default());
    let line = kurbo::Line::new((0.0, 0.0), (100.0, 0.0)).to_path(0.1);
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    let l = layout(FontDb::global(), &t);
    assert!(l.overflow && !l.glyphs.is_empty());
    let shown: Vec<_> = source_clusters(&l).into_iter().map(|(byte, _)| byte).collect();
    let last = shown.last().copied().unwrap_or(0);
    let start: Vec<_> = s.char_indices().map(|(i, _)| i).take_while(|i| *i <= last).collect();
    assert_eq!(shown, start, "the glyphs shown are the text's start");
    let x = |byte: usize| l.glyphs.iter().find(|g| g.byte == byte).map(|g| g.origin.x).unwrap();
    assert!(x(0) > x(last), "the text runs right to left along the path");
}

/// On a curve with spacing, where a glyph's step depends on where it sits, what fits is measured
/// where the glyphs are placed: the start of the text shows, and every glyph of it.
#[test]
fn overflowing_rtl_type_on_a_spaced_curve_keeps_the_start_of_its_text() {
    let s = "שלום, עולם! אבג ".repeat(6);
    // Straight, then tightly curved: glyphs take other steps there.
    let mut path = BezPath::new();
    path.move_to((0.0, 0.0));
    path.line_to((60.0, 0.0));
    path.extend(kurbo::Arc::new((60.0, 12.0), (12.0, 12.0), -std::f64::consts::FRAC_PI_2, std::f64::consts::PI, 0.0).append_iter(0.1));
    let mut t = TextObject::point(Point::ZERO, &s, CharStyle::default());
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&path), start: 0.0, end: None };
    for spacing in (-12..=12).map(|i| f64::from(i) * 5.0) {
        t.path_spacing = spacing;
        let l = layout(FontDb::global(), &t);
        assert!(l.overflow && !l.glyphs.is_empty());
        let shown: Vec<_> = source_clusters(&l).into_iter().map(|(byte, _)| byte).collect();
        let last = shown.last().copied().unwrap_or(0);
        let start: Vec<_> = s.char_indices().map(|(i, _)| i).take_while(|i| *i <= last).collect();
        assert_eq!(shown, start, "the glyphs shown are the text's start ({spacing})");
    }
}

/// A left-to-right line with right-to-left text in it fits as it is laid out: a period that
/// hangs past the end bracket (Roman Hanging Punctuation) stays, and nothing overflows.
#[test]
fn mixed_type_on_a_path_hangs_its_final_period() {
    let s = "bא.";
    let line = kurbo::Line::new((0.0, 0.0), (400.0, 0.0)).to_path(0.1);
    let mut t = TextObject::point(Point::ZERO, s, CharStyle::default());
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: None };
    t.para.roman_hanging = true;
    let advances: Vec<f64> = layout(FontDb::global(), &t).glyphs.iter().map(|g| g.advance).collect();
    assert_eq!(advances.len(), 3);
    // The end bracket halfway through the period, with path beyond it.
    let end = advances[0] + advances[1] + advances[2] * 0.5;
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: Some(end / 400.0) };
    let l = layout(FontDb::global(), &t);
    assert!(l.glyphs.iter().any(|g| g.byte == s.len() - 1), "the period shows");
    assert!(!l.overflow, "all of it fits");
}

/// `n` Hebrew letters on `path` from `start` to `end` (fractions of its length), one run each, the
/// letter at `i` tracked so that it takes `steps[i % steps.len()]` points: what each takes with no
/// tracking is measured first, and what each takes when tracked is checked.
fn stepped_hebrew(db: &FontDb, n: usize, steps: &[f64], path: &BezPath, (start, end): (f64, Option<f64>)) -> TextObject {
    let letters = ['א', 'ב', 'ג', 'ד'];
    let style = CharStyle::default();
    let mut t = TextObject::point(Point::ZERO, "", style.clone());
    t.runs = (0..n).map(|i| TextRun { text: letters[i % letters.len()].to_string(), style: style.clone(), inline: None }).collect();
    let long = kurbo::Line::new((0.0, 0.0), (100_000.0, 0.0)).to_path(0.1);
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&long), start: 0.0, end: None };
    let advances = |t: &TextObject| {
        let l = layout(db, t);
        assert!(!l.overflow);
        let mut a: Vec<(usize, f64)> = l.glyphs.iter().map(|g| (g.byte, g.advance)).collect();
        a.sort_by_key(|&(byte, _)| byte);
        assert_eq!(a.len(), n, "one glyph per letter");
        a.into_iter().map(|(_, adv)| adv).collect::<Vec<_>>()
    };
    let plain = advances(&t);
    for (i, (run, adv)) in t.runs.iter_mut().zip(&plain).enumerate() {
        run.style.tracking = (steps[i % steps.len()] - adv) / style.size * 1000.0;
        assert!((-1000.0..=10000.0).contains(&run.style.tracking), "tracking {} is in the range commands allow", run.style.tracking);
    }
    for (i, adv) in advances(&t).into_iter().enumerate() {
        assert!((adv - steps[i % steps.len()]).abs() < 1e-9, "letter {i} takes {adv}");
    }
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(path), start, end };
    t
}

/// Right-to-left type on a path that overflows shows the longest start of its text whose glyphs
/// fit, even where a shorter start doesn't fit: a letter tracked to take the line back (a negative
/// step) lets a longer start fit than the one before it.
#[test]
fn overflowing_rtl_type_on_a_path_shows_the_longest_start_that_fits() {
    use vectorcraft_doc::Justify;
    let db = FontDb::with_font_dirs(vec![]);
    // The span runs from x = 0 to x = 10, with path on both sides of it.
    let line = kurbo::Line::new((-100.0, 0.0), (100.0, 0.0)).to_path(0.1);
    let t = stepped_hebrew(&db, 4, &[6.0, 6.0, -3.0, 6.0], &line, (0.5, Some(0.55)));
    // Letters 0 and 1 take 12 points, more than the span holds; letters 0 to 2 take 9 and fit:
    // in visual order letter 2 (-3), then 1 and 0 (6 each). All four take 15.
    for (justify, s0) in [(Justify::Right, 1.0), (Justify::Auto, 1.0), (Justify::Center, 0.5), (Justify::Left, 0.0)] {
        let mut t = t.clone();
        t.para.justify = justify;
        let l = layout(&db, &t);
        assert!(l.overflow, "{justify:?}");
        assert_eq!(l.lines.first().map(|line| line.end), Some(6), "{justify:?}: the first three letters show");
        assert_eq!(l.glyphs.len(), 3, "{justify:?}");
        let x = |byte: usize| l.glyphs.iter().find(|g| g.byte == byte).map(|g| g.origin.x);
        for (byte, at) in [(4, s0), (2, s0 - 3.0), (0, s0 + 3.0)] {
            assert!(x(byte).is_some_and(|x| (x - at).abs() < 1e-6), "{justify:?}: letter at byte {byte} at {:?}, not {at}", x(byte));
        }
    }
}

/// The longest start that fits is the one found by arranging every start in turn, in mixed text
/// whose letters take the line forward and back: with spaces and controls at the end of a start
/// (UAX #9 L1), isolates, embeddings, several paragraphs and either base direction.
#[test]
fn the_longest_rtl_start_on_a_path_is_the_one_each_start_gives() {
    use vectorcraft_doc::Justify;
    let db = FontDb::with_font_dirs(vec![]);
    let texts = [
        "abc אבג de  שלום  ",
        "שלום עולם, hello world 123 שלום  ",
        "a \u{2067}אב \u{2069} cd אב  \u{2066}x ",
        "אב גד\nef גה  \nשלום ab ",
        "\u{202B}abc \u{202C} אב \u{200B} cd\u{0301} ",
    ];
    let tracking = [-900.0, 300.0, -400.0, 0.0, 800.0, -1000.0, 150.0];
    let line = kurbo::Line::new((0.0, 0.0), (200.0, 0.0)).to_path(0.1);
    let mut overflowed = 0;
    for s in texts {
        let style = CharStyle::default();
        let mut t = TextObject::point(Point::ZERO, "", style.clone());
        t.runs = s
            .chars()
            .enumerate()
            .map(|(i, c)| TextRun { text: c.to_string(), style: CharStyle { tracking: tracking[i % tracking.len()], ..style.clone() }, inline: None })
            .collect();
        for direction in [None, Some(ParaDirection::RightToLeft), Some(ParaDirection::LeftToRight)] {
            for justify in [Justify::Right, Justify::Center, Justify::Left, Justify::Auto] {
                for end in (1..=25).map(|i| f64::from(i) * 0.02) {
                    t.para.direction = direction;
                    t.para.justify = justify;
                    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(&line), start: 0.0, end: Some(end) };
                    let (found, each) = (layout(&db, &t), crate::layout::layout_trying_each_start(&db, &t));
                    let case = format!("{s:?} {direction:?} {justify:?} {end}");
                    overflowed += usize::from(found.overflow);
                    assert_eq!(found.overflow, each.overflow, "{case}");
                    assert_eq!(found.lines.first().map(|l| l.end), each.lines.first().map(|l| l.end), "{case}");
                    let placed = |l: &TextLayout| l.glyphs.iter().map(|g| (g.byte, g.origin.x)).collect::<Vec<_>>();
                    assert_eq!(placed(&found), placed(&each), "{case}");
                }
            }
        }
    }
    assert!(overflowed > 500, "{overflowed} of the layouts overflow");
}

/// Finding the longest start that fits in a long right-to-left text whose letters take the line
/// back does not arrange the glyphs again for every start, nor for a search over them.
#[test]
fn the_longest_rtl_start_on_a_path_is_found_without_arranging_each_start() {
    use vectorcraft_doc::Justify;
    let db = FontDb::with_font_dirs(vec![]);
    // Every 4 letters take 15 points, but 2 letters into a group the line is 3 points longer than
    // after 3: with 940 points, 251 letters (939 points) fit and 250 (942) don't.
    let line = kurbo::Line::new((0.0, 0.0), (940.0, 0.0)).to_path(0.1);
    let t = stepped_hebrew(&db, 2000, &[6.0, 6.0, -3.0, 6.0], &line, (0.0, None));
    let mut cases = Vec::new();
    for justify in [Justify::Right, Justify::Center, Justify::Left] {
        let mut t = t.clone();
        t.para.justify = justify;
        cases.push((format!("{justify:?}"), t.clone(), 2));
        // Spacing on a straight path changes no step.
        t.path_spacing = 5.0;
        cases.push((format!("{justify:?} spaced"), t.clone(), 2));
        // Hanging punctuation: starts are arranged one by one, from the longest that could fit.
        t.path_spacing = 0.0;
        t.para.roman_hanging = true;
        cases.push((format!("{justify:?} hanging"), t, 3));
    }
    for (case, t, most) in cases {
        let before = crate::layout::path_arrangements();
        let l = layout(&db, &t);
        let arrangements = crate::layout::path_arrangements() - before;
        assert!(l.overflow, "{case}");
        assert_eq!(l.lines.first().map(|line| line.end), Some(251 * 'א'.len_utf8()), "{case}: 251 letters show");
        assert_eq!(l.glyphs.len(), 251, "{case}");
        assert!(arrangements <= most, "{case}: {arrangements} arrangements");
    }
}

/// Long right-to-left type on a curved, spaced path with hanging punctuation, whose letters take the
/// line forward and back in turn, is arranged a bounded number of times however long the text is,
/// and the start it shows fits.
#[test]
fn rtl_type_on_a_curve_whose_letters_take_the_line_back_is_arranged_a_bounded_number_of_times() {
    use vectorcraft_doc::Justify;
    let db = FontDb::with_font_dirs(vec![]);
    let n = 600;
    let circle = kurbo::Circle::new((0.0, 0.0), 200.0).to_path(0.1);
    let t = stepped_hebrew(&db, n, &[6.0, -4.0], &circle, (0.0, Some(0.05)));
    for justify in [Justify::Right, Justify::Left] {
        for spacing in [20.0, -20.0] {
            let mut t = t.clone();
            t.para.justify = justify;
            t.para.roman_hanging = true;
            t.path_spacing = spacing;
            let case = format!("{justify:?} spacing {spacing}");
            let before = crate::layout::path_arrangements();
            let l = layout(&db, &t);
            let arrangements = crate::layout::path_arrangements() - before;
            let end = l.lines.first().map_or(0, |line| line.end);
            // The whole text, at most 32 starts one by one, a binary search over 600, and the start shown.
            assert!(arrangements <= 44, "{case}: {arrangements} arrangements, overflow {}, end {end}", l.overflow);
            assert!(l.overflow, "{case}");
            assert!(end > 0, "{case}: some letters show");
            assert_eq!(l.glyphs.len(), end / 'א'.len_utf8(), "{case}: every letter of the start shows");
            let each = crate::layout::layout_trying_each_start(&db, &t);
            assert!(end <= each.lines.first().map_or(0, |line| line.end), "{case}: no start longer than the longest that fits");
        }
    }
}

/// The caret of a right-to-left letter that takes the line back stands before that of the letter drawn in front of it.
/// Spacing moves nothing on a straight path, so the arrows visit the carets there as they do without it.
#[test]
fn arrows_go_back_to_the_caret_of_a_letter_that_takes_the_line_back() {
    let db = FontDb::with_font_dirs(vec![]);
    let line = kurbo::Line::new((0.0, 0.0), (400.0, 0.0)).to_path(0.1);
    // In visual order letter 2 takes 10 points, letter 1 goes 4 back and letter 0 takes 10.
    let mut t = stepped_hebrew(&db, 3, &[10.0, -4.0, 10.0], &line, (0.0, None));
    for spacing in [0.0, 1.0] {
        t.path_spacing = spacing;
        let l = layout(&db, &t);
        assert!(!l.overflow, "Spacing {spacing}");
        let stops: Vec<usize> = std::iter::successors(Some(6), |&byte| Some(caret_horizontal(&l, byte, true))).take(4).collect();
        assert_eq!(stops, [6, 2, 4, 0], "Spacing {spacing}");
    }
}

/// `s` set on `path` from its start.
fn on_path(s: &str, path: &BezPath) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, s, CharStyle { size: 20.0, ..Default::default() });
    t.kind = TextKind::OnPath { path: craft_geom::PathData::from_bezpath(path), start: 0.0, end: None };
    t
}

/// Whether the caret `(top, bottom)` crosses the baseline at `at`, square to the direction `angle`.
fn stands_at((top, bottom): (Point, Point), at: Point, angle: f64) -> bool {
    let (along, down) = (kurbo::Vec2::new(angle.cos(), angle.sin()), kurbo::Vec2::new(-angle.sin(), angle.cos()));
    [top - at, bottom - at].iter().all(|v| v.dot(along).abs() < 1e-6) && (top - at).dot(down) < 0.0 && (bottom - at).dot(down) > 0.0
}

#[test]
fn a_split_caret_on_a_curve_turns_each_mark_with_its_own_letter() {
    let s = "abc שלום xyz";
    let circle = kurbo::Circle::new((0.0, 0.0), 60.0).to_path(0.1);
    let l = layout(FontDb::global(), &on_path(s, &circle));
    assert!(!l.overflow);
    let hebrew = s.find('ש').unwrap()..s.find('ם').unwrap() + 'ם'.len_utf8();
    let glyph = |byte: usize| l.glyphs.iter().find(|g| g.byte == byte).unwrap();
    let start = |g: &PositionedGlyph| g.origin;
    let end = |g: &PositionedGlyph| g.origin + kurbo::Vec2::from_angle(g.angle) * g.advance;

    // Into the Hebrew: after the space before it, and at the right of its first letter.
    let (space, shin) = (glyph(hebrew.start - 1), glyph(hebrew.start));
    let (top, bottom, rtl) = alternate_caret_position(&l, hebrew.start).expect("two places");
    assert!(rtl);
    assert!(stands_at((top, bottom), end(space), space.angle));
    assert!(stands_at(caret_position(&l, hebrew.start), end(shin), shin.angle));
    assert!((space.angle - shin.angle).abs() > 0.1, "setup: the curve turns between the marks");

    // Out of it: at the left of its last letter, and before the space after it.
    let (mem, space) = (glyph(hebrew.end - 'ם'.len_utf8()), glyph(hebrew.end));
    let (top, bottom, rtl) = alternate_caret_position(&l, hebrew.end).expect("two places");
    assert!(!rtl);
    assert!(stands_at((top, bottom), start(mem), mem.angle));
    assert!(stands_at(caret_position(&l, hebrew.end), start(space), space.angle));

    for byte in [0, 1, hebrew.start + 'ש'.len_utf8(), s.len()] {
        assert!(alternate_caret_position(&l, byte).is_none(), "one place at {byte}");
    }
}

#[test]
fn a_split_caret_mark_can_stand_past_the_end_of_the_path() {
    // Set right to left, the Latin word comes last along the path.
    let s = "abcשלום";
    let arc = |sweep: f64| kurbo::Arc::new((0.0, 0.0), (60.0, 60.0), 0.0, sweep, 0.0).to_path(0.01);
    let set = |sweep: f64| {
        let mut t = on_path(s, &arc(sweep));
        t.para.direction = Some(ParaDirection::RightToLeft);
        // Letters closed up round the outside of the curve: the last one reaches past its step.
        t.path_spacing = 15.0;
        layout(FontDb::global(), &t)
    };
    let (taken, _) = set(4.0).path_fill.unwrap();
    let sweep = (taken + 0.5) / 60.0;
    let l = set(sweep);
    assert!(!l.overflow, "setup: the whole text fits");
    let c = l.glyphs.iter().find(|g| g.byte == 2).unwrap();
    let edge = c.origin + kurbo::Vec2::from_angle(c.angle) * c.advance;
    let (finish, onward) = (Point::new(60.0 * sweep.cos(), 60.0 * sweep.sin()), kurbo::Vec2::new(-sweep.sin(), sweep.cos()));
    assert!((edge - finish).dot(onward) > 0.0, "setup: the last letter ends past the path");

    let (top, bottom, rtl) = alternate_caret_position(&l, 3).expect("two places");
    assert!(rtl);
    assert!(stands_at((top, bottom), edge, c.angle));
}

#[test]
fn a_split_caret_needs_both_letters_on_the_path() {
    let s = "abc שלום";
    let boundary = s.find('ש').unwrap();
    let line = |len: f64| kurbo::Line::new((0.0, 0.0), (len, 0.0)).to_path(0.1);
    let l = layout(FontDb::global(), &on_path(s, &line(400.0)));
    assert!(alternate_caret_position(&l, boundary).is_some());
    let shin = l.glyphs.iter().find(|g| g.byte == boundary).unwrap();
    let latin: f64 = l.glyphs.iter().filter(|g| g.byte < boundary).map(|g| g.advance).sum();
    let l = layout(FontDb::global(), &on_path(s, &line(latin + shin.advance * 0.5)));
    assert!(l.overflow && !l.glyphs.is_empty(), "setup: some of the text fits");
    assert!(l.glyphs.iter().all(|g| g.byte < boundary), "setup: only the Latin fits");
    assert!(alternate_caret_position(&l, boundary).is_none());
}

/// Two marks that meet at their tops but lean apart, as at a sharp corner of the path, are two places.
#[test]
fn split_caret_marks_that_share_only_their_tops_both_show() {
    let s = "abc שלום";
    let boundary = s.find('ש').unwrap();
    let mut l = layout(FontDb::global(), &on_path(s, &kurbo::Line::new((0.0, 0.0), (400.0, 0.0)).to_path(0.1)));
    let (top, bottom) = caret_position(&l, boundary);
    let ascent = l.lines[0].ascent;
    // Turn the space before the Hebrew to run down the page, its end where its mark's top meets the caret's.
    let space = l.glyphs.iter_mut().find(|g| g.byte == boundary - 1).unwrap();
    space.angle = std::f64::consts::FRAC_PI_2;
    let edge = top - kurbo::Vec2::new(ascent, 0.0);
    space.origin = edge - kurbo::Vec2::new(0.0, space.advance);

    let (other_top, other_bottom, rtl) = alternate_caret_position(&l, boundary).expect("two places");
    assert!(rtl);
    assert!((other_top - top).hypot() < 1e-9, "setup: the tops meet");
    assert!((other_bottom - bottom).hypot() > 1.0);
    assert!(stands_at((other_top, other_bottom), edge, std::f64::consts::FRAC_PI_2));
}

/// Type that starts before its open path hides the letters there: a hidden letter on either side of
/// the boundary leaves the caret one place, and a letter with one glyph of several hidden still counts.
#[test]
fn a_split_caret_has_no_mark_at_a_letter_hidden_before_the_path() {
    use vectorcraft_doc::Justify;
    let s = "abc שלום";
    // Set left to right the Latin and its space come first along the path, right to left the Hebrew and the space.
    for (direction, boundary) in [(ParaDirection::LeftToRight, s.find('ש').unwrap()), (ParaDirection::RightToLeft, 3)] {
        let set = |start: f64| {
            let mut t = on_path(s, &kurbo::Line::new((0.0, 0.0), (400.0, 0.0)).to_path(0.1));
            t.para.direction = Some(direction);
            t.para.justify = Justify::Left;
            let TextKind::OnPath { start: from, .. } = &mut t.kind else { panic!("type on a path") };
            *from = start;
            layout(FontDb::global(), &t)
        };
        let shown = |l: &TextLayout, byte: usize| l.glyphs.iter().any(|g| g.byte <= byte && byte < g.byte + g.len && !g.off_path);
        let mut l = set(0.0);
        assert!(alternate_caret_position(&l, boundary).is_some(), "{direction:?}: setup, both letters show");

        let i = l.glyphs.iter().position(|g| g.byte + g.len == boundary).unwrap();
        let mut hidden = l.glyphs[i].clone();
        (hidden.advance, hidden.width, hidden.off_path) = (0.0, 0.0, true);
        let whole = alternate_caret_position(&l, boundary);
        l.glyphs.insert(i, hidden);
        l.lines[0].glyph_end += 1;
        assert_eq!(alternate_caret_position(&l, boundary), whole, "{direction:?}: a letter partly hidden");

        let l = set(0.0);
        let edge = l.glyphs.iter().filter(|g| if boundary == 3 { g.byte >= 3 } else { g.byte < boundary }).map(|g| g.origin.x + g.advance);
        let l = set(-edge.fold(0.0, f64::max) / 400.0);
        assert_ne!(shown(&l, boundary - 1), shown(&l, boundary), "{direction:?}: setup, one side is hidden");
        assert_eq!(alternate_caret_position(&l, boundary), None, "{direction:?}");
    }
}

/// A mark in a cluster of its own letter (a Hebrew point, which comes before the letter in visual
/// order and takes no room) moves neither mark of the caret off the letter's edges.
#[test]
fn a_caret_on_a_path_measures_a_letter_with_its_marks() {
    let s = "abc ש xyz";
    let circle = kurbo::Circle::new((0.0, 0.0), 60.0).to_path(0.1);
    let mut l = layout(FontDb::global(), &on_path(s, &circle));
    let shin = s.find('ש').unwrap();
    let after = shin + 'ש'.len_utf8();
    let carets =
        |l: &TextLayout| (caret_position(l, shin), alternate_caret_position(l, shin), caret_position(l, after), alternate_caret_position(l, after));
    let plain = carets(&l);
    assert!(plain.1.is_some() && plain.3.is_some(), "setup: a split caret on both sides");
    let i = l.glyphs.iter().position(|g| g.byte == shin).unwrap();
    let mut point = l.glyphs[i].clone();
    (point.advance, point.width) = (0.0, 0.0);
    l.glyphs.insert(i, point);
    l.lines[0].glyph_end += 1;
    assert_eq!(carets(&l), plain);
}
