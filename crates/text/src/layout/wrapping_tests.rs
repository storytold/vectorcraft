use super::*;
use std::sync::Arc;

fn synthetic_glyphs(specs: &[(usize, usize, f64, char)]) -> Vec<SGlyph> {
    // The face is only a required SGlyph field here; advances and cluster boundaries below are
    // entirely synthetic, so the regressions don't depend on a particular font's shaping.
    static DB: std::sync::OnceLock<FontDb> = std::sync::OnceLock::new();
    let db = DB.get_or_init(|| FontDb::with_font_dirs(vec![]));
    let face = db.face("Source Sans 3", "Regular").expect("bundled test face");
    specs
        .iter()
        .map(|&(byte, len, adv, ch)| SGlyph {
            face: Arc::clone(&face),
            gid: 0,
            byte,
            len,
            run: 0,
            adv,
            mark: false,
            tracking: 0.0,
            dx: 0.0,
            dy: 0.0,
            kern_shift: 0.0,
            aki_shift: 0.0,
            aki: 0.0,
            tsume_shift: 0.0,
            tsume: 0.0,
            sx: 1.0,
            sy: 1.0,
            spacing_em: face.units_per_em(),
            spacing: 0.0,
            bshift: 0.0,
            rotation: 0.0,
            turns_in_cell: false,
            turn: None,
            flat_turn_center: None,
            ascent: 8.0,
            descent: 2.0,
            leading: 0.0,
            cap: 6.0,
            xh: 4.0,
            ch,
            tcy: None,
            wari: None,
            inline: None,
            word_end: false,
            keeps_word: false,
            keeps_next: false,
            joins_next: false,
            lead: 0.0,
            proportional: false,
            vpal: None,
            level: unicode_bidi::Level::ltr(),
            no_break: false,
            vertical_roman: false,
            upright: false,
            cursive: false,
            hyphen_language: crate::hyphen::Language::English,
            hyphen: None,
            hyphen_stroked: false,
        })
        .collect()
}

fn source_range(glyphs: &[SGlyph], start: usize, end: usize) -> Range<usize> {
    let first = glyphs.get(start).expect("nonempty source range");
    let last = glyphs.get(end - 1).expect("nonempty source range");
    first.byte..last.byte + last.len
}

/// Both composers consume language-specific points even when a font subdivides vowel signs.
#[test]
fn indic_hyphenation_reaches_both_composers_without_splitting_marks() {
    let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    for (tag, syllable) in [
        ("hi", "कि"),
        ("mr", "कि"),
        ("gu", "કિ"),
        ("bn", "কি"),
        ("pa", "ਕਿ"),
        ("ta", "கி"),
        ("te", "కి"),
        ("kn", "ಕಿ"),
        ("ml", "കി"),
        ("or", "କି"),
        ("as", "কি"),
        ("sa", "कि"),
        ("ne", "कि"),
        ("kok", "कि"),
        ("mai", "कि"),
        ("bho", "कि"),
        ("ks-Deva", "कि"),
    ] {
        let text = syllable.repeat(8);
        // Deliberately subdivide each grapheme, as a fallback font may do. Marks are word
        // characters but must never become a break, even at a shaping cluster boundary.
        let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 1.0, ch)).collect();
        let mut glyphs = synthetic_glyphs(&specs);
        for glyph in &mut glyphs {
            glyph.hyphen_language = crate::hyphen::Language::from_tag(Some(tag));
            glyph.sx = 0.001;
        }
        let cands = candidates(&text, &glyphs, Some(&opts), Kinsoku::None);
        assert_eq!(cands.iter().filter(|b| b.hyphen > 0.0).map(|b| b.end).collect::<Vec<_>>(), (2..16).step_by(2).collect::<Vec<_>>(), "{tag}");
        let (end, hyphen) = break_line(
            &text,
            &glyphs,
            0,
            4.5,
            &[],
            36.0,
            0.0,
            Some((&opts, 0.0)),
            Burasagari::None,
            Kinsoku::None,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            &[],
            None,
        );
        assert_eq!((end, hyphen), (4, true), "{tag}");
        let params = Params { justify_last: false, ragged: true, tolerance: 1.0, uniform_from: 0, hyphen_limit: 0, balance: false };
        let lines = compose(&glyphs, &|_| 4.5, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params).expect("every-line composition");
        assert!(lines.iter().any(|(_, hyphen)| *hyphen), "{tag}");
        assert!(!lines.is_empty());
        assert!(lines.iter().all(|(end, _)| end % 2 == 0), "{tag}: {lines:?}");
        let limited = Params { hyphen_limit: 1, ..params };
        if let Some(lines) = compose(&glyphs, &|_| 4.5, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &limited) {
            assert!(lines.len() > 1);
            assert!(lines.windows(2).all(|pair| !pair[0].1 || !pair[1].1), "{tag}: {lines:?}");
        }
    }
}

#[test]
fn composition_trim_stays_along_the_line_when_a_character_rotates() {
    let db = FontDb::with_font_dirs(vec![]);
    let style = CharStyle::default();
    let opts = LayoutOptions::default();
    for angle in [0.0_f64, std::f64::consts::FRAC_PI_4, std::f64::consts::FRAC_PI_2] {
        let origin = Point::new(100.0, 80.0);
        let pre = Affine::translate(origin.to_vec2()) * Affine::rotate(angle);
        let draw = |rotation: f64, lead: f64| {
            let mut glyph = synthetic_glyphs(&[(0, 1, 30.0, 'A')]).remove(0);
            glyph.sx = 0.02;
            glyph.sy = 0.02;
            glyph.dx = 2.0;
            glyph.dy = -1.0;
            glyph.bshift = 4.0;
            glyph.kern_shift = 3.0;
            glyph.rotation = rotation;
            let turn = crate::shape::Turn { cell: 15.0, own: 10.0, up: 6.0, rise: 0.0, width: 30.0, along: 0.5, follows: false };
            glyph.turn = (rotation != 0.0).then_some(turn);
            glyph.lead = lead;
            let mut cx = Ctx {
                on_path: angle != 0.0,
                db: &db,
                text: "A",
                runs: vec![(0..1, &style)],
                set_runs: Vec::new(),
                inlines: vec![None],
                faces: vec![std::cell::OnceCell::new()],
                hyphens: HashMap::new(),
                default: style.clone(),
                opts: &opts,
                vertical: false,
                whole_widths: None,
                source_spacing: None,
                upright_cluster: None,
                tcy_block: None,
                out: TextLayout::default(),
            };
            cx.emit(&glyph, pre, origin, angle, 30.0 - lead, 0);
            cx.out.glyphs.remove(0)
        };
        let expected = Vec2::new(-angle.cos(), -angle.sin()) * 5.0;
        for rotation in [0.0, 45.0, 90.0, -90.0] {
            let (plain, trimmed) = (draw(rotation, 0.0), draw(rotation, 5.0));
            assert!(!trimmed.outline.elements().is_empty(), "fixture has drawn geometry");
            let shift = trimmed.xf * Point::ZERO - plain.xf * Point::ZERO;
            assert!((shift - expected).hypot() < 1e-9, "line {angle}, character {rotation}: {shift:?} versus {expected:?}");
            let center_shift = trimmed.xf * trimmed.turn_center - plain.xf * plain.turn_center;
            assert!((center_shift - expected).hypot() < 1e-9, "composition moves the turning center along the line: {center_shift:?}");
            let unrotated = draw(0.0, 5.0);
            let actual = (trimmed.xf * trimmed.unturned).as_coeffs();
            let center = if rotation == 0.0 { 0.0 } else { 5.0 };
            let centered = Affine::translate(Vec2::new(angle.cos(), angle.sin()) * center) * unrotated.xf;
            assert!(actual.iter().zip(centered.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-9), "removing rotation keeps composition placement");
        }
    }
}

#[test]
fn greedy_wrap_keeps_an_oversized_first_cluster_and_its_source_range() {
    let text = "بَت";
    let glyphs = synthetic_glyphs(&[(0, 4, 2.0, 'ب'), (0, 4, 2.0, 'ب'), (4, 2, 1.0, 'ت')]);

    let (end, hyphenated) = break_line(
        text,
        &glyphs,
        0,
        3.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::Hard,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    );

    assert!(!hyphenated);
    assert_eq!(end, 2, "oversized base-plus-mark cluster must stay together");
    assert_eq!(source_range(&glyphs, 0, end), 0..4);
    assert_eq!(glyphs.get(end).map(|g| g.byte), Some(4));
}

#[test]
fn greedy_wrap_keeps_an_oversized_cluster_after_a_line_start_atomic() {
    let text = "بَتَث";
    let glyphs = synthetic_glyphs(&[(0, 4, 1.0, 'ب'), (4, 4, 2.0, 'ت'), (4, 4, 2.0, 'ت'), (8, 2, 1.0, 'ث')]);

    let (first_end, _) = break_line(
        text,
        &glyphs,
        0,
        3.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::Hard,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    );
    assert_eq!(first_end, 1);
    assert_eq!(source_range(&glyphs, 0, first_end), 0..4);

    let (second_end, hyphenated) = break_line(
        text,
        &glyphs,
        first_end,
        3.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::Hard,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    );

    assert!(!hyphenated);
    assert_eq!(second_end, 3, "oversized cluster at the next line start must stay together");
    assert_eq!(source_range(&glyphs, first_end, second_end), 4..8);
    assert_eq!(glyphs.get(second_end).map(|g| g.byte), Some(8));
}

/// An Arabic word longer than its line breaks between two letters, each kept with its mark, where
/// the line's end falls inside a letter. Needs a font with Arabic (skipped without one).
#[test]
fn narrow_arabic_area_wrap_keeps_base_and_mark_together_when_supported() {
    let db = FontDb::global();
    let Some(face) = db.face_covering('ب').filter(|face| face.covers('َ')) else {
        assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "Noto Sans Arabic is required");
        eprintln!("SKIPPED: narrow_arabic_area_wrap_keeps_base_and_mark_together_when_supported; no font covers Arabic");
        return;
    };
    let text = &"بَ".repeat(30);
    let style = CharStyle { font_family: face.family.clone(), font_style: face.style.clone(), size: 20.0, ..CharStyle::default() };
    let bidi = para_bidi(text, None);
    let levels = bidi.as_ref().map_or(&[][..], |info| &info.levels);
    let mut shaped = Vec::new();
    shape_range(db, text, 0..text.len(), &[(0..text.len(), &style)], &[], &OtFeatures::default(), levels, &mut shaped);
    // Each letter's first byte, how many glyphs draw it with its mark, and their advance.
    let letters: Vec<(usize, usize, f64)> =
        shaped.chunk_by(|a, b| a.byte == b.byte).map(|c| (c[0].byte, c.len(), c.iter().map(|g| g.adv).sum())).collect();
    assert_eq!(letters.len(), 30, "{}: a letter and its mark are one cluster: {letters:?}", face.family);
    assert!(letters.iter().all(|&(_, glyphs, _)| glyphs >= 2), "{}: a letter and its mark are two glyphs: {letters:?}", face.family);
    // A line that ends in the middle of the letter that takes the word past 60 points.
    let mut width = 0.0;
    let cut = letters.iter().position(|&(_, _, advance)| {
        width += advance;
        width > 60.0
    });
    let cut = cut.expect("the word is wider than 60 points");
    let (cut_byte, _, cut_advance) = letters[cut];
    width -= cut_advance / 2.0;

    let mut object = TextObject::point(Point::ZERO, text.as_str(), style);
    object.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 100.0).to_path(0.1)) };
    let result = layout_with(db, &object, &LayoutOptions::default());

    assert_eq!(result.lines.first().map(|line| line.end), Some(cut_byte), "{letters:?}");
    // No glyph of the letter that is cut stays on the first line, its mark included.
    let last = result.glyphs.iter().filter(|g| g.line == 0).map(|g| g.byte).max();
    let next = result.glyphs.iter().filter(|g| g.line > 0).map(|g| g.byte).min();
    assert_eq!((last, next), (Some(letters[cut - 1].0), Some(cut_byte)));
}

/// No Break keeps the marked characters on one line, including across a space, and moves a
/// marked run that does not fit to the next line whole.
#[test]
fn no_break_keeps_marked_characters_on_one_line() {
    let text = "A B";
    let plain = synthetic_glyphs(&[(0, 1, 10.0, 'A'), (1, 1, 4.0, ' '), (2, 1, 10.0, 'B')]);
    let (end, hyphen) = break_line(
        text,
        &plain,
        0,
        16.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    );
    assert!(!hyphen);
    assert_eq!(end, 2, "without the mark the line ends after the space");

    let mut marked = plain;
    for g in &mut marked {
        g.no_break = true;
    }
    let (end, hyphen) = break_line(
        text,
        &marked,
        0,
        16.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    );
    assert!(!hyphen);
    assert_eq!(end, 3, "the marked words stay together even though they are wider than the line");

    // 日 and 本 may break between them. Marked, they move together when they do not fit after "A ".
    let text = "A 日本";
    let mut glyphs = synthetic_glyphs(&[(0, 1, 8.0, 'A'), (1, 1, 2.0, ' '), (2, 3, 10.0, '日'), (5, 3, 10.0, '本')]);
    glyphs[2].no_break = true;
    glyphs[3].no_break = true;
    let (end, _) = break_line(
        text,
        &glyphs,
        0,
        22.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    );
    assert_eq!(end, 2, "the marked pair moves to the next line together");
    let (end, _) = break_line(
        text,
        &glyphs,
        end,
        15.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    );
    assert_eq!(end, 4, "on its own line the pair stays together even when it is wider than the line");

    let breaks = candidates(text, &glyphs, None, Kinsoku::None);
    assert!(breaks.iter().all(|b| b.end != 3), "no break between the marked characters: {breaks:?}");
}

/// A soft hyphen inside a No Break run is not a place a line may break, so the word is measured
/// across it, as wide as [`break_line`] keeps it.
#[test]
fn word_width_measures_across_a_soft_hyphen_inside_a_no_break_run() {
    let mut glyphs = synthetic_glyphs(&[(0, 1, 10.0, 'A'), (1, 2, 0.0, '\u{00ad}'), (3, 1, 10.0, 'B'), (4, 1, 10.0, 'C')]);
    // The hyphen a soft hyphen adds comes from the face, scaled to well under 10 pt.
    for g in &mut glyphs {
        g.sx = 0.001;
    }
    let plain = breaking::word_width(&glyphs, 0, &[], Kinsoku::None, Burasagari::None);
    assert!(plain < 30.0, "without the mark the word ends at the soft hyphen: {plain}");
    for g in &mut glyphs {
        g.no_break = true;
    }
    let marked = breaking::word_width(&glyphs, 0, &[], Kinsoku::None, Burasagari::None);
    assert!((marked - 30.0).abs() < 1e-9, "the marked run is measured whole: {marked}");
}

/// A forced line break ends the word [`breaking::word_width`] measures, inside a No Break run too,
/// and a soft hyphen just before it adds no hyphen, as [`break_line`] sets the line.
#[test]
fn word_width_stops_at_a_forced_line_break() {
    let mut glyphs = synthetic_glyphs(&[(0, 1, 10.0, 'A'), (1, 3, 5.0, '\u{2028}'), (4, 1, 10.0, 'B'), (5, 1, 10.0, 'C')]);
    for g in &mut glyphs {
        g.no_break = true;
    }
    let marked = breaking::word_width(&glyphs, 0, &[], Kinsoku::None, Burasagari::None);
    assert!((marked - 10.0).abs() < 1e-9, "the marked run ends at the forced line break: {marked}");

    let mut glyphs = synthetic_glyphs(&[(0, 1, 10.0, 'A'), (1, 2, 0.0, '\u{00ad}'), (3, 3, 5.0, '\u{2028}'), (6, 1, 10.0, 'B')]);
    // The hyphen a soft hyphen adds comes from the face, scaled to well under 10 pt.
    for g in &mut glyphs {
        g.sx = 0.001;
    }
    let plain = breaking::word_width(&glyphs, 0, &[], Kinsoku::None, Burasagari::None);
    assert!((plain - 10.0).abs() < 1e-9, "no hyphen before the forced line break: {plain}");
    for g in &mut glyphs {
        g.no_break = true;
    }
    let marked = breaking::word_width(&glyphs, 0, &[], Kinsoku::None, Burasagari::None);
    assert!((marked - 10.0).abs() < 1e-9, "the marked run ends at the forced line break: {marked}");
}

/// Synthetic full-width characters `text`, each 10 pt wide on a 10 pt em.
fn full_width(text: &str) -> Vec<SGlyph> {
    let specs: Vec<(usize, usize, f64, char)> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 10.0, ch)).collect();
    let mut glyphs = synthetic_glyphs(&specs);
    for g in &mut glyphs {
        g.sx = 10.0 / g.face.units_per_em();
        g.sy = g.sx;
    }
    glyphs
}

/// Kinsoku Shori Type, in a measure of 15 full-width characters: a closing bracket that would
/// start the next line is pushed in onto the line with Push In First, and the character before
/// it is pushed out with it with Push Out First and Push Out Only. Push Out First pushes in when
/// pushing out would leave the line two characters short (an opening bracket goes too). A line
/// that cannot close up enough pushes out, and with Kinsoku None the types do nothing.
#[test]
fn kinsoku_shori_type_pushes_a_closing_bracket_in_or_out() {
    use KinsokuShoriType::{PushInFirst, PushOutFirst, PushOutOnly};
    let hung = |text: &str, width: f64, kinsoku: Kinsoku, ty: KinsokuShoriType, hanging: bool| {
        break_line(text, &full_width(text), 0, width, &[], 36.0, 0.0, None, Burasagari::None, kinsoku, ty, hanging, false, &[], None).0
    };
    let end = |text: &str, width: f64, kinsoku: Kinsoku, ty: KinsokuShoriType| hung(text, width, kinsoku, ty, false);
    let text = "一二三四五六七八九十一二三四五」六";
    assert_eq!(end(text, 150.0, Kinsoku::Hard, PushInFirst), 16, "」 is pushed in");
    assert_eq!(end(text, 150.0, Kinsoku::Hard, PushOutFirst), 14, "五 is pushed out with 」");
    assert_eq!(end(text, 150.0, Kinsoku::Hard, PushOutOnly), 14, "五 is pushed out with 」");
    assert_eq!(end(text, 150.0, Kinsoku::Soft, PushInFirst), 16, "Soft keeps 」 off the line start too");
    assert_eq!(end(text, 150.0, Kinsoku::None, PushInFirst), 15, "no kinsoku: 」 starts the next line");

    let bracketed = "一二三四五六七八九十一二三「四」六";
    assert_eq!(end(bracketed, 150.0, Kinsoku::Hard, PushOutFirst), 16, "pushing out 「四 would leave two ems");
    assert_eq!(end(bracketed, 150.0, Kinsoku::Hard, PushInFirst), 16);
    assert_eq!(end(bracketed, 150.0, Kinsoku::Hard, PushOutOnly), 13);

    // Latin brackets and quotation marks are pushed in too: an opening one that would end the
    // line, and a closing one after a Latin letter that would start the next.
    for opening in ["一二三四五六七八九十一二三四(五六", "一二三四五六七八九十一二三四\u{201c}五六"] {
        assert_eq!(end(opening, 150.0, Kinsoku::Hard, PushInFirst), 16, "{opening}: the bracket and 五 are pushed in");
        assert_eq!(end(opening, 150.0, Kinsoku::Hard, PushOutOnly), 14, "{opening}: the bracket is pushed out with 五");
    }
    let latin = "一二三四五六七八九十一二三四a)";
    assert_eq!(end(latin, 150.0, Kinsoku::Hard, PushInFirst), 16, ") is pushed in");
    assert_eq!(end(latin, 150.0, Kinsoku::Hard, PushOutOnly), 14, "a is pushed out with )");
    // A push-in does not end at a soft hyphen: taking `b` and the soft hyphen in would fit, the
    // whole word `bc` does not, so the line pushes out.
    let shy = format!("{}a)b\u{ad}c", "一".repeat(31));
    assert_eq!(end(&shy, 320.0, Kinsoku::Hard, PushInFirst), 31);
    assert_eq!(end(&shy, 320.0, Kinsoku::Hard, PushOutOnly), 31);
    // Nor at a space after an opening bracket, which would leave the bracket ending the line.
    let spaced = format!("{}「「 A", "一".repeat(14));
    assert_eq!(end(&spaced, 150.0, Kinsoku::Hard, PushInFirst), 14);
    assert_eq!(end(&spaced, 150.0, Kinsoku::Hard, PushOutOnly), 14);
    // With hanging punctuation on, the gap before a full stop that may hang at the line's end is
    // not counted: the other nine gaps close by 9 pt, short of the 10 pt the full stop needs. With
    // it off, all ten gaps close and the full stop is pushed in.
    let stop = format!("{}五.", "一".repeat(9));
    assert_eq!(hung(&stop, 100.0, Kinsoku::Hard, PushInFirst, true), 9);
    assert_eq!(hung(&stop, 100.0, Kinsoku::Hard, PushOutOnly, true), 9);
    assert_eq!(end(&stop, 100.0, Kinsoku::Hard, PushInFirst), 11);
    assert_eq!(end(&stop, 100.0, Kinsoku::Hard, PushOutOnly), 9);

    // Two gaps close by at most 2 pt, not the 5 pt 」 needs.
    let short = "一二」三";
    assert_eq!(end(short, 25.0, Kinsoku::Hard, PushInFirst), 1, "too little to close up: 二 is pushed out");

    // A line holding a tab pushes out. Here the tab reaches the default stop at 36 pt, so pushing
    // out leaves the line one em short, though the tab glyph's own advance is 10 pt.
    let tabbed = "一\t二三四五六七八九十一二」六";
    assert_eq!(end(tabbed, 146.0, Kinsoku::Hard, PushOutOnly), 12);
    assert_eq!(end(tabbed, 146.0, Kinsoku::Hard, PushOutFirst), 12);
    assert_eq!(end(tabbed, 146.0, Kinsoku::Hard, PushInFirst), 12);
}

/// Kinsoku Shori Type counts only the gaps justification closes: a line holding right-to-left
/// text pushes out, the gaps close by a tenth of the em at the characters' Horizontal Scale, and
/// no gap closes inside a shaped cluster.
#[test]
fn kinsoku_shori_type_counts_the_gaps_that_close() {
    use KinsokuShoriType::{PushInFirst, PushOutOnly};
    // A line holding right-to-left text is reordered before it is drawn, so the gaps that close
    // differ from the ones counted here: it pushes out.
    let mixed = "一二三א五六七八九十一二三四五」六";
    let mut glyphs = full_width(mixed);
    glyphs[3].level = unicode_bidi::Level::rtl();
    let mixed_end = |ty: KinsokuShoriType| {
        break_line(mixed, &glyphs, 0, 150.0, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, ty, false, false, &[], None).0
    };
    assert_eq!(mixed_end(PushInFirst), 14, "right-to-left text on the line: 五 is pushed out with 」");
    assert_eq!(mixed_end(PushOutOnly), 14);

    // The gaps close by a tenth of the em at the characters' Horizontal Scale: at 200% Vertical
    // Scale five gaps still close by 5 pt, short of the 10 pt 」 needs.
    let tall = "一二三四五」六";
    let mut glyphs = full_width(tall);
    for g in &mut glyphs {
        g.sy *= 2.0;
    }
    let tall_end = |ty: KinsokuShoriType| {
        break_line(tall, &glyphs, 0, 50.0, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, ty, false, false, &[], None).0
    };
    assert_eq!(tall_end(PushInFirst), 4, "Vertical Scale does not widen the gaps: 五 is pushed out with 」");
    // Standing upright in a column, they close by a tenth of the em at the Vertical Scale: 10 pt.
    let column_end = |ty: KinsokuShoriType| {
        break_line(tall, &glyphs, 0, 50.0, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, ty, false, true, &[], None).0
    };
    assert_eq!(column_end(PushInFirst), 6, "」 is pushed in");
    assert_eq!(column_end(PushOutOnly), 4);

    // No gap closes inside a shaped cluster. 二 is two glyphs here, so the line has five gaps to
    // close by 5 pt, short of the 6 pt it overflows by.
    let mut glyphs = full_width(tall);
    glyphs[1].adv = 5.0;
    let half = glyphs[1].clone();
    glyphs.insert(2, half);
    let split_end = |width: f64| {
        break_line(tall, &glyphs, 0, width, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, PushInFirst, false, false, &[], None).0
    };
    assert_eq!(split_end(54.0), 5, "五 is pushed out with 」");
    assert_eq!(split_end(55.0), 7, "five gaps close by 5 pt: 」 is pushed in");
}

/// The half and quarter ems Mojikumi takes off punctuation are of the em along the line: at the
/// Horizontal Scale in a row, and at the Vertical Scale for a mark standing upright in a column.
#[test]
fn mojikumi_halves_the_em_along_the_line() {
    let mut glyphs = full_width("」「・");
    for g in &mut glyphs {
        // A glyph an em wide, standing for the font's vertical form of the mark.
        let em = g.face.units_per_em();
        g.gid = (1..5000).find(|&gid| (g.face.advance(gid) - em).abs() <= em * 0.1).expect("a full-width glyph");
        g.sy = g.sx * 2.0;
    }
    for (vertical, em) in [(false, 10.0), (true, 20.0)] {
        let half = |i: usize, kind| super::vertical::punct_half(&glyphs[i], kind, vertical).expect("full-width punctuation");
        let quarter = super::vertical::dot_quarter(&glyphs[2], vertical).expect("a full-width dot");
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(half(0, Punct::Closing), em * 0.5) && near(half(1, Punct::Opening), em * 0.5), "vertical {vertical}");
        assert!(near(quarter, em * 0.25), "vertical {vertical}: {quarter}");
        let mut halved = glyphs.clone();
        assert_eq!(super::vertical::halve_punctuation(&mut halved, vertical), [true, false, true]);
        for g in &halved {
            assert!(near(g.adv, 10.0 - em * 0.5), "vertical {vertical}, {}: {}", g.ch, g.adv);
        }
        let mut shared = glyphs.clone();
        assert_eq!(super::vertical::compress_punctuation(&mut shared, vertical), [true, false, false]);
        assert!(near(shared[0].adv, 10.0 - em * 0.5), "」 before 「 loses its half: {}", shared[0].adv);
    }
}

/// A zero-width joiner between two CJK characters takes no gap of its own: the layout closes the
/// one gap between the characters on either side, so the push-in counts five gaps (5 pt), short of
/// the 6 pt the line overflows by.
#[test]
fn kinsoku_shori_type_counts_no_gap_at_a_format_control() {
    let text = "一二\u{200D}三四五」六";
    let mut glyphs = full_width(text);
    glyphs[2].adv = 0.0;
    let end = |width: f64| {
        break_line(
            text,
            &glyphs,
            0,
            width,
            &[],
            36.0,
            0.0,
            None,
            Burasagari::None,
            Kinsoku::Hard,
            KinsokuShoriType::PushInFirst,
            false,
            false,
            &[],
            None,
        )
        .0
    };
    assert_eq!(end(54.0), 5, "五 is pushed out with 」");
    assert_eq!(end(55.0), 7, "five gaps close by 5 pt: 」 is pushed in");
}

/// A line with a tab that does not fit as drawn ends at the latest break that does, even when an
/// earlier break does not fit.
#[test]
fn a_tabbed_line_ends_at_the_latest_break_that_fits_as_drawn() {
    let text = "a\tb c d e";
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 1.0, ch)).collect();
    let glyphs = synthetic_glyphs(&specs);
    // Breaks after the spaces end the line before glyphs 4, 6 and 8; the paragraph ends at 9.
    let drawn_fits = |end: usize, _hyphenated: bool| end == 4 || end == 8;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        text,
        &glyphs,
        0,
        100.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (8, false));
}

/// A tabbed line measured as drawn hangs a burasagari full stop that overflows only when the stop
/// is drawn at the line's right end (last in the visual order of the line's levels, whatever its
/// own level) and the line before it fits as drawn with no line-end trim on its last glyph;
/// otherwise it ends at the latest legal break that fits as drawn.
#[test]
fn a_tabbed_burasagari_mark_hangs_only_at_the_drawn_end_of_a_fitting_line() {
    let text = "a \t\u{05D0} 漢。";
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 10.0, ch)).collect();
    let mut glyphs = synthetic_glyphs(&specs);
    glyphs[3].level = unicode_bidi::Level::rtl();
    // The text without its tab is 60 pt wide at 。 (glyph 6), past 55 pt; kinsoku keeps 。 off a line
    // start, so the latest legal break before it ends the line before 漢 (glyph 5).
    let end = |glyphs: &[SGlyph], line_end: &[f64], fits: Option<&dyn Fn(usize, bool) -> bool>| {
        break_line(
            text,
            glyphs,
            0,
            55.0,
            &[],
            36.0,
            0.0,
            None,
            Burasagari::Standard,
            Kinsoku::Hard,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            line_end,
            fits,
        )
    };
    let all_fit = |_end: usize, _hyphenated: bool| true;
    assert_eq!(end(&glyphs, &[], Some(&all_fit)), (7, false), "drawn at the right end of a line that fits: 。 hangs");
    let body_too_wide = |end: usize, _hyphenated: bool| end <= 5;
    assert_eq!(end(&glyphs, &[], Some(&body_too_wide)), (5, false), "the line before 。 is too wide as drawn");
    let mut trimmed = vec![0.0; glyphs.len()];
    trimmed[5] = 2.0;
    assert_eq!(end(&glyphs, &trimmed, Some(&all_fit)), (5, false), "the line before 。 fits only with 漢 trimmed");
    let level = |n: u8| unicode_bidi::Level::new(n).unwrap_or_else(|_| panic!("level {n}"));
    glyphs[6].level = level(2);
    assert_eq!(end(&glyphs, &[], Some(&all_fit)), (7, false), "。 set left to right in right-to-left text is drawn at the right end");
    glyphs[6].level = level(1);
    assert_eq!(end(&glyphs, &[], Some(&all_fit)), (7, false), "。 alone right to left after 漢 is drawn at the right end");
    glyphs[5].level = level(1);
    assert_eq!(end(&glyphs, &[], Some(&all_fit)), (5, false), "。 right to left after 漢 in the same run is drawn inside the line");
    glyphs[6].level = level(2);
    assert_eq!(end(&glyphs, &[], Some(&all_fit)), (5, false), "。 left to right inside the right-to-left run of 漢 is drawn inside the line");
}

/// A burasagari full stop that No Break keeps with the character after it does not hang: the line
/// would end with that character, which is drawn inside the line, so it ends at an earlier break.
#[test]
fn a_burasagari_mark_kept_with_the_next_character_does_not_hang() {
    let text = "漢漢。漢";
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 10.0, ch)).collect();
    let mut glyphs = synthetic_glyphs(&specs);
    let end = |glyphs: &[SGlyph]| {
        break_line(
            text,
            glyphs,
            0,
            25.0,
            &[],
            36.0,
            0.0,
            None,
            Burasagari::Standard,
            Kinsoku::Hard,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            &[],
            None,
        )
    };
    assert_eq!(end(&glyphs), (3, false), "alone, 。 overflows by 5 pt and hangs");
    glyphs[2].no_break = true;
    glyphs[3].no_break = true;
    assert_eq!(end(&glyphs), (1, false), "kept with the 漢 after it, 。 does not end the line");
}

/// A line with a tab and right-to-left text pushes a closing bracket out with every Kinsoku Shori
/// Type, where the same widths without them push it in.
#[test]
fn push_in_leaves_a_tabbed_right_to_left_line_to_push_out() {
    use vectorcraft_doc::{TabAlign, TabStop};
    let tabbed = "\u{05D0}\t一二三四五」六";
    let mut glyphs = full_width(tabbed);
    glyphs[0].level = unicode_bidi::Level::rtl();
    glyphs[1].adv = 2.0;
    let tabs = [TabStop { position: 12.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
    let all_fit = |_end: usize, _hyphenated: bool| true;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&all_fit);
    // 」 (glyph 7) ends 72 pt along, 5 pt past the measure: five gaps close by 1 pt each.
    let end = |ty| break_line(tabbed, &glyphs, 0, 67.0, &tabs, 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, ty, false, false, &[], fits);
    for ty in [KinsokuShoriType::PushInFirst, KinsokuShoriType::PushOutFirst, KinsokuShoriType::PushOutOnly] {
        assert_eq!(end(ty), (6, false), "{ty:?}: 五 is pushed out with 」");
    }
    let plain = "ax一二三四五」六";
    let mut glyphs = full_width(plain);
    glyphs[1].adv = 2.0;
    let pushed = break_line(
        plain,
        &glyphs,
        0,
        67.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::Hard,
        KinsokuShoriType::PushInFirst,
        false,
        false,
        &[],
        None,
    );
    assert_eq!(pushed, (8, false), "without the tab and right-to-left text, 」 is pushed in");
}

/// Past the breaks a tabbed line measures one by one, it ends at the latest break without a hyphen
/// that fits as drawn, whatever the breaks with a hyphen between them measure.
#[test]
fn a_long_tabbed_line_ends_at_the_latest_plain_break_that_fits_as_drawn() {
    // a (0), tab (1), then b, a soft hyphen, b and a space for each u: breaks before 4 + 4u (with a
    // hyphen) and 6 + 4u.
    let text = format!("a\t{}", "b\u{AD}b ".repeat(400));
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 1.0, ch)).collect();
    let glyphs = synthetic_glyphs(&specs);
    let drawn_fits = |end: usize, hyphenated: bool| !hyphenated && end <= 606;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        1e6,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (606, false));
}

/// A line with a tab that overflows in the order of its text at many clusters stays whole when it
/// fits as drawn.
#[test]
fn a_tabbed_line_that_fits_as_drawn_stays_whole_past_many_clusters() {
    use vectorcraft_doc::{TabAlign, TabStop};
    let text = format!("a\t{}", "b ".repeat(600));
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 0.1, ch)).collect();
    let glyphs = synthetic_glyphs(&specs);
    let tabs = [TabStop { position: 500.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
    // In the text's order the line is 500 pt and 120 pt of text wide; drawn, it fits.
    let drawn_fits = |_end: usize, _hyphenated: bool| true;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        600.0,
        &tabs,
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (glyphs.len(), false));
}

/// A line of tabs and glyphs without width stops reading once its tabs reach past the frame: the
/// rest of the paragraph is not measured.
#[test]
fn a_tabbed_line_stops_reading_where_its_tabs_reach_past_the_frame() {
    let text = format!("a{}", "\tx ".repeat(2000));
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), if ch == 'a' { 1.0 } else { 0.0 }, ch)).collect();
    let glyphs = synthetic_glyphs(&specs);
    let furthest = std::cell::Cell::new(0);
    let drawn_fits = |end: usize, _hyphenated: bool| {
        furthest.set(furthest.get().max(end));
        end <= 4
    };
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        100.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (4, false));
    assert!(furthest.get() < 100, "measured up to glyph {}", furthest.get());
}

/// A tab to an explicit stop past the frame stops a line from reading on: the rest of the paragraph
/// is not measured.
#[test]
fn a_tab_to_a_stop_past_the_frame_stops_the_line_reading() {
    use vectorcraft_doc::{TabAlign, TabStop};
    let text = format!("a b\t{}", "x ".repeat(2000));
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), if ch == 'x' { 0.0 } else { 1.0 }, ch)).collect();
    let glyphs = synthetic_glyphs(&specs);
    let tabs = [TabStop { position: 500.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
    let furthest = std::cell::Cell::new(0);
    let drawn_fits = |end: usize, _hyphenated: bool| {
        furthest.set(furthest.get().max(end));
        end <= 2
    };
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        100.0,
        &tabs,
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (2, false));
    assert!(furthest.get() < 100, "measured up to glyph {}", furthest.get());
}

/// A tabbed line that ends in a word with more hyphenation points than are measured one by one ends
/// at the latest point that fits as drawn.
#[test]
fn a_tabbed_line_ends_at_the_latest_hyphenation_point_that_fits_as_drawn() {
    let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    // a (0), tab (1), then a word of 400 syllables of two glyphs from glyph 2: points before 4, 6, ...
    let text = format!("a\t{}", "कि".repeat(400));
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 1.0, ch)).collect();
    let mut glyphs = synthetic_glyphs(&specs);
    for glyph in &mut glyphs {
        glyph.hyphen_language = crate::hyphen::Language::from_tag(Some("hi"));
        glyph.sx = 0.001;
    }
    let drawn_fits = |end: usize, _hyphenated: bool| end <= 50;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        600.0,
        &[],
        36.0,
        0.0,
        Some((&opts, 0.0)),
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (50, true));
}

/// A glyph with a negative advance after a tab draws the line short of the tab's stop: a line that
/// fits as drawn stays whole.
#[test]
fn a_negative_advance_after_a_tab_keeps_a_fitting_line_whole() {
    let text = "a\tb";
    let glyphs = synthetic_glyphs(&[(0, 1, 1.0, 'a'), (1, 1, 1.0, '\t'), (2, 1, -20.0, 'b')]);
    let drawn_fits = |_end: usize, _hyphenated: bool| true;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        text,
        &glyphs,
        0,
        30.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (3, false));
    // Two right tabs can align on the same stop when the text after the second steps back: the
    // second tab does not reach the next stop.
    use vectorcraft_doc::{TabAlign, TabStop};
    let text = "a\tb\tc";
    let glyphs = synthetic_glyphs(&[(0, 1, 1.0, 'a'), (1, 1, 1.0, '\t'), (2, 1, 1.0, 'b'), (3, 1, 1.0, '\t'), (4, 1, -10.0, 'c')]);
    let tabs = [100.0, 500.0].map(|position| TabStop { position, align: TabAlign::Right, leader: String::new(), align_on: '.' });
    let ended = break_line(
        text,
        &glyphs,
        0,
        200.0,
        &tabs,
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (5, false));
}

/// A tabbed line of glyphs with negative advances, past the frame in the order of its text: `a`,
/// a tab to the default stop at 36 pt, `y` stepping back 1 pt, then `n` times `b` (1 pt), `z`
/// (−1 pt) and a space, so its glyphs other than the tab never fill the frame. Its breaks end the
/// line before glyph 2 and before 6 + 3u for each u.
fn stepping_back_tabbed_line(n: usize) -> (String, Vec<SGlyph>) {
    let text = format!("a\ty{}", "bz ".repeat(n));
    let specs: Vec<_> = text
        .char_indices()
        .map(|(byte, ch)| {
            let adv = match ch {
                'y' | 'z' => -1.0,
                ' ' => 0.0,
                _ => 1.0,
            };
            (byte, ch.len_utf8(), adv, ch)
        })
        .collect();
    let glyphs = synthetic_glyphs(&specs);
    (text, glyphs)
}

/// A tabbed line with glyphs stepping back stops reading a bounded number of breaks past where it
/// overflows in the order of its text: a long paragraph is not read to its end to set one line.
#[test]
fn a_tabbed_line_stepping_back_stops_reading_past_its_overflow() {
    let (text, glyphs) = stepping_back_tabbed_line(2000);
    // The latest break the line reads is the first it measures as drawn.
    let furthest = std::cell::Cell::new(0);
    let measured = std::cell::Cell::new(0usize);
    let drawn_fits = |end: usize, _hyphenated: bool| {
        furthest.set(furthest.get().max(end));
        measured.set(measured.get() + 1);
        end <= 10
    };
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        30.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (9, false));
    // 1,024 breaks past the overflow at `y`: the break before glyph 6 + 3 × 1,023.
    assert_eq!(furthest.get(), 3075, "read up to glyph {} of {}", furthest.get(), glyphs.len());
    assert!(measured.get() <= 1100, "measured {} breaks as drawn", measured.get());
}

/// Where a tabbed line with glyphs stepping back stops reading, it ends at the latest break read
/// that fits as drawn, even when a break past those fits too.
#[test]
fn a_tabbed_line_stepping_back_ends_at_the_latest_break_read_that_fits() {
    let (text, glyphs) = stepping_back_tabbed_line(1500);
    let end = |drawn_fits: &dyn Fn(usize, bool) -> bool| {
        break_line(
            &text,
            &glyphs,
            0,
            30.0,
            &[],
            36.0,
            0.0,
            None,
            Burasagari::None,
            Kinsoku::None,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            &[],
            Some(drawn_fits),
        )
    };
    // The break before glyph 4002 is past the 1,024 breaks read after the overflow (up to 3075).
    assert_eq!(end(&|end: usize, _: bool| end <= 10 || end == 4002), (9, false));
    // A break among those read keeps its place.
    assert_eq!(end(&|end: usize, _: bool| end <= 10 || end == 600), (600, false));
    assert_eq!(end(&|end: usize, _: bool| end <= 10 || end == 3075), (3075, false));
}

/// A tabbed line with glyphs stepping back that stops reading at a soft hyphen ending the text ends
/// there without a hyphen, as a line that reads to the end of the text does.
#[test]
fn a_tabbed_line_stepping_back_ends_at_a_final_soft_hyphen_without_a_hyphen() {
    // The 1,023 spaces and the soft hyphen are the 1,024 breaks the line reads past its overflow.
    let text = format!("a\ty{}b\u{00AD}", "bz ".repeat(1023));
    let specs: Vec<_> = text
        .char_indices()
        .map(|(byte, ch)| {
            let adv = match ch {
                'y' | 'z' => -1.0,
                ' ' | '\u{00AD}' => 0.0,
                _ => 1.0,
            };
            (byte, ch.len_utf8(), adv, ch)
        })
        .collect();
    let glyphs = synthetic_glyphs(&specs);
    let len = glyphs.len();
    let drawn_fits = |end: usize, _hyphenated: bool| end <= 10 || end == len;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        30.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (len, false));
}

/// A tabbed line with glyphs stepping back whose last break read comes right before a forced line
/// break ends after the forced break, so the next line does not start with it and draw empty.
#[test]
fn a_tabbed_line_stepping_back_keeps_a_forced_break_after_its_last_break_read() {
    // The 1,024th space is the 1,024th break past the overflow, and glyph 3075 after it is U+2028.
    let text = format!("a\ty{}\u{2028}bbb", "bz ".repeat(1024));
    let specs: Vec<_> = text
        .char_indices()
        .map(|(byte, ch)| {
            let adv = match ch {
                'y' | 'z' => -1.0,
                ' ' | '\u{2028}' => 0.0,
                _ => 1.0,
            };
            (byte, ch.len_utf8(), adv, ch)
        })
        .collect();
    let glyphs = synthetic_glyphs(&specs);
    assert_eq!(glyphs[3075].ch, '\u{2028}');
    let drawn_fits = |end: usize, _hyphenated: bool| end <= 10 || end >= 3075;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        30.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (3076, false));
}

/// A tab to a default or left stop does not read the text after it, which only right, center and
/// decimal stops align: the first tab of a long paragraph does not read the paragraph to its end.
#[test]
fn a_tab_to_a_default_or_left_stop_reads_no_text_after_it() {
    use vectorcraft_doc::{TabAlign, TabStop};
    let (_, glyphs) = stepping_back_tabbed_line(2000);
    let read = std::cell::Cell::new(0usize);
    let rest = || glyphs[2..].iter().inspect(|_| read.set(read.get() + 1));
    let left = [TabStop { position: 100.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
    assert_eq!(tab_advance(&[], 36.0, 0.0, 1.0, rest()).0, 35.0);
    assert_eq!(tab_advance(&left, 36.0, 0.0, 1.0, rest()).0, 99.0);
    assert_eq!(read.get(), 0, "read {} glyphs after the tab", read.get());
    // A right stop reads up to the next tab and aligns that text on the stop.
    let right = [TabStop { position: 100.0, align: TabAlign::Right, leader: String::new(), align_on: '.' }];
    let short = synthetic_glyphs(&[(0, 1, 2.0, 'b'), (1, 1, 3.0, 'b'), (2, 1, 0.0, '\t'), (3, 1, 7.0, 'b')]);
    assert_eq!(tab_advance(&right, 36.0, 0.0, 1.0, short.iter()).0, 94.0);
}

/// A long tabbed line with a glyph that steps back ends at the latest break that fits as drawn, even
/// where a later break than one that does not fit fits again.
#[test]
fn a_long_tabbed_line_that_steps_back_ends_at_the_latest_break_that_fits_as_drawn() {
    // a (0), tab (1), then b and a space for each u: breaks before 4 + 2u.
    let text = format!("a\t{}", "b ".repeat(400));
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), if byte == 2 { -0.5 } else { 1.0 }, ch)).collect();
    let glyphs = synthetic_glyphs(&specs);
    let drawn_fits = |end: usize, _hyphenated: bool| end <= 10 || end == 200;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        1e6,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (200, false));
}

/// A tabbed line with a glyph that steps back, ending in a word with more hyphenation points than
/// are measured one by one, ends at the latest point that fits as drawn.
#[test]
fn a_tabbed_line_that_steps_back_ends_at_the_latest_hyphenation_point_that_fits_as_drawn() {
    let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    // a (0), tab (1), then a word of 400 syllables of two glyphs from glyph 2: points before 4, 6, ...
    let text = format!("a\t{}", "कि".repeat(400));
    let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), if byte == 2 { -1.0 } else { 1.0 }, ch)).collect();
    let mut glyphs = synthetic_glyphs(&specs);
    for glyph in &mut glyphs {
        glyph.hyphen_language = crate::hyphen::Language::from_tag(Some("hi"));
        glyph.sx = 0.001;
    }
    let drawn_fits = |end: usize, _hyphenated: bool| end <= 20 || end == 50;
    let fits: Option<&dyn Fn(usize, bool) -> bool> = Some(&drawn_fits);
    let ended = break_line(
        &text,
        &glyphs,
        0,
        600.0,
        &[],
        36.0,
        0.0,
        Some((&opts, 0.0)),
        Burasagari::None,
        Kinsoku::None,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        fits,
    );
    assert_eq!(ended, (50, true));
}

/// Mojikumi: the greedy breaker measures a line as it is set, with its last character narrowed
/// (`line_end`): 」 set half width ends a measure of three and a half characters. Only the last
/// glyph of the last cluster counts, and only where the line may end.
#[test]
fn greedy_wrap_counts_the_narrower_line_end() {
    use KinsokuShoriType::{PushInFirst, PushOutFirst, PushOutOnly};
    let text = "一二三」四五六";
    let glyphs = full_width(text);
    let mut credit = vec![0.0; glyphs.len()];
    credit[3] = 5.0;
    let end = |glyphs: &[SGlyph], width: f64, burasagari: Burasagari, line_end: &[f64]| {
        break_line(text, glyphs, 0, width, &[], 36.0, 0.0, None, burasagari, Kinsoku::Hard, PushOutOnly, false, false, line_end, None).0
    };
    assert_eq!(end(&glyphs, 35.0, Burasagari::None, &credit), 4, "」 half width fits");
    assert_eq!(end(&glyphs, 35.0, Burasagari::None, &[]), 2, "」 full width does not: 三 goes with it");
    assert_eq!(end(&glyphs, 34.0, Burasagari::None, &credit), 2, "half width is still too wide");
    // A credit that isn't finite counts for nothing, and one larger than the glyph for its advance.
    assert_eq!(end(&glyphs, 35.0, Burasagari::None, &[0.0, 0.0, 0.0, f64::INFINITY]), 2);
    assert_eq!(end(&glyphs, 35.0, Burasagari::None, &[0.0, 0.0, 0.0, f64::NAN]), 2);
    assert_eq!(end(&glyphs, 30.0, Burasagari::None, &[0.0, 0.0, 0.0, 100.0]), 4, "at most 10 pt off");
    assert_eq!(end(&glyphs, 29.0, Burasagari::None, &[0.0, 0.0, 0.0, 100.0]), 2);

    // The line may not end after 三 (、 follows it): its credit does not keep it on the line, so 、
    // does not hang after a line already wider than the measure.
    let comma = "一二三、";
    let glyphs = full_width(comma);
    let end = |line_end: &[f64]| {
        break_line(comma, &glyphs, 0, 25.0, &[], 36.0, 0.0, None, Burasagari::Standard, Kinsoku::Hard, PushOutOnly, false, false, line_end, None).0
    };
    assert_eq!(end(&[0.0, 0.0, 5.0, 0.0]), 2);

    // Kinsoku Shori Type measures both lines as they are set. Pushing 。 in leaves the line 5 pt
    // wider than the measure with 。 half width, which its five gaps close.
    let pushed = "一二三四」。六";
    let glyphs = full_width(pushed);
    let end = |ty: KinsokuShoriType, line_end: &[f64]| {
        break_line(pushed, &glyphs, 0, 50.0, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, ty, false, false, line_end, None).0
    };
    let stop = [0.0, 0.0, 0.0, 0.0, 0.0, 5.0, 0.0];
    assert_eq!(end(PushInFirst, &stop), 6, "。 is pushed in");
    assert_eq!(end(PushInFirst, &[]), 3, "full width, the gaps can't close enough");
    // Push Out First: pushing out to after 」, set half width, leaves the line 15 pt short, more
    // than an em, so 四 is pushed in.
    let pushed = format!("{}二」「四", "一".repeat(10));
    let glyphs = full_width(&pushed);
    let end = |line_end: &[f64]| {
        break_line(&pushed, &glyphs, 0, 130.0, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, PushOutFirst, false, false, line_end, None).0
    };
    let mut bracket = vec![0.0; glyphs.len()];
    bracket[11] = 5.0;
    assert_eq!(end(&bracket), 14, "四 is pushed in");
    assert_eq!(end(&[]), 12, "full width, pushing out leaves the line one em short: 「四 go on");

    // 三 is two glyphs of one cluster: the credit of its first glyph does not count.
    let text = "一二三";
    let mut glyphs = full_width(text);
    glyphs[2].adv = 5.0;
    let half = glyphs[2].clone();
    glyphs.insert(3, half);
    let end = |line_end: &[f64]| {
        break_line(text, &glyphs, 0, 26.0, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::None, PushOutOnly, false, false, line_end, None).0
    };
    assert_eq!(end(&[0.0, 0.0, 4.0, 0.0]), 2, "the cluster stays whole and goes to the next line");
    assert_eq!(end(&[0.0, 0.0, 0.0, 4.0]), 4, "its last glyph's credit keeps it on the line");
}

/// Mojikumi: the every-line composer measures each candidate line with its last character narrowed
/// (`end_credit`), never by more than that glyph's advance, and a line ending in a hyphen ends with
/// the hyphen.
#[test]
fn composition_counts_the_narrower_line_end() {
    let text = "一二三」四五六";
    let glyphs = full_width(text);
    let cands = candidates(text, &glyphs, None, Kinsoku::Hard);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    let lines = |width: f64, end_credit: &dyn Fn(usize) -> f64, cands: &[Breakpoint]| {
        compose(&glyphs, &|_| width, &|_| 0.0, end_credit, cands, (&[], &[]), &params)
    };
    let half = |t: usize| if t == 4 { 5.0 } else { 0.0 };
    assert_eq!(lines(35.0, &half, &cands), Some(vec![(4, false), (7, false)]));
    let solid = lines(35.0, &|_| 0.0, &cands).expect("composed");
    assert!(solid.iter().all(|&(end, _)| end != 4), "」 full width does not end the first line: {solid:?}");
    // At most the glyph's advance; a credit that isn't finite counts for nothing.
    assert_eq!(lines(30.0, &|t| if t == 4 { 100.0 } else { 0.0 }, &cands).and_then(|l| l.first().copied()), Some((4, false)));
    assert!(lines(35.0, &|_| f64::NAN, &cands).is_some_and(|l| l.iter().all(|&(end, _)| end != 4)));
    // No credit for a line ending in a hyphen.
    let hyphenated = [Breakpoint { end: 4, hyphen: 1.0, drawn: true }];
    assert_eq!(lines(38.0, &half, &hyphenated), None);
    assert_eq!(lines(40.0, &half, &[Breakpoint { end: 4, hyphen: 0.0, drawn: true }]), Some(vec![(4, true), (7, false)]));
    assert_eq!(lines(38.0, &half, &[Breakpoint { end: 4, hyphen: 0.0, drawn: false }]), Some(vec![(4, false), (7, false)]));
}

/// A line measure for `compose_with`: every line is `width` wide, its state is the glyph it starts
/// at, and the search stops once `calls` lines were measured.
struct Measured {
    width: f64,
    calls: usize,
    /// A line from a start past this one finds the frame full.
    full_after: usize,
}

impl crate::composer::Measure for Measured {
    type State = usize;
    fn first(&mut self) -> usize {
        0
    }
    fn line(&mut self, &start: &usize, _: usize, end: usize) -> Result<Option<(f64, usize)>, crate::composer::Exhausted> {
        if self.calls == 0 {
            return Err(crate::composer::Exhausted);
        }
        self.calls -= 1;
        Ok((start <= self.full_after).then_some((self.width, end)))
    }
}

/// The every-line composer with a line measure that follows the lines above: it breaks as with
/// fixed widths when the widths are the same, finds no composition when the frame is full before
/// the paragraph ends, and gives up when the measure's search stops.
#[test]
fn composition_with_a_measure_from_the_lines_above() {
    let text = "가나다 라마바";
    let glyphs = korean(text, false);
    let cands = candidates(text, &glyphs, None, Kinsoku::Hard);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    let with = |calls: usize, full_after: usize| {
        let mut measure = Measured { width: 50.0, calls, full_after };
        crate::composer::compose_with(&glyphs, &mut measure, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params)
    };
    let fixed = compose(&glyphs, &|_| 50.0, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params);
    assert_eq!(fixed, Some(vec![(4, false), (7, false)]));
    assert_eq!(with(usize::MAX, usize::MAX), fixed);
    assert_eq!(with(usize::MAX, 0), None, "no room for a second line");
    assert_eq!(with(1, usize::MAX), None, "the search stopped");
}

/// A line measure for `compose_with` whose lines are `narrow` wide, and `wide` wide when they reach
/// past glyph `from` (a line made taller there, and set lower in a frame that widens).
struct Widening {
    narrow: f64,
    wide: f64,
    from: usize,
}

impl crate::composer::Measure for Widening {
    type State = usize;
    fn first(&mut self) -> usize {
        0
    }
    fn line(&mut self, _: &usize, _: usize, end: usize) -> Result<Option<(f64, usize)>, crate::composer::Exhausted> {
        Ok(Some((if end > self.from { self.wide } else { self.narrow }, end)))
    }
    fn may_widen(&mut self, _: &usize, _: usize, end: usize) -> bool {
        end <= self.from
    }
}

/// A line too long for its room does not end the composer's search from its start while a longer
/// line may get more room: the longer line is tried and set.
#[test]
fn composition_tries_a_longer_line_that_gets_more_room() {
    let text = "가나다 라마바";
    let glyphs = korean(text, false);
    let cands = candidates(text, &glyphs, None, Kinsoku::Hard);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    // "가나다" is 30 wide and does not fit 25; the whole paragraph reaches past glyph 4 and fits 100.
    let mut measure = Widening { narrow: 25.0, wide: 100.0, from: 4 };
    let lines = crate::composer::compose_with(&glyphs, &mut measure, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params);
    assert_eq!(lines, Some(vec![(7, false)]));
}

/// A line measure for `compose_with` whose lines can't be set until they reach past glyph `from`
/// (a line made taller there steps down the frame by its own leading, to a band the shorter
/// line's steps miss), and are `wide` wide from there.
struct Unplaced {
    wide: f64,
    from: usize,
}

impl crate::composer::Measure for Unplaced {
    type State = usize;
    fn first(&mut self) -> usize {
        0
    }
    fn line(&mut self, _: &usize, _: usize, end: usize) -> Result<Option<(f64, usize)>, crate::composer::Exhausted> {
        Ok((end > self.from).then_some((self.wide, end)))
    }
    fn may_widen(&mut self, _: &usize, _: usize, end: usize) -> bool {
        end <= self.from
    }
}

/// A line that can't be set does not end the composer's search from its start while a longer line
/// may be placed elsewhere: the longer line is tried and set.
#[test]
fn composition_tries_a_longer_line_after_one_that_cannot_be_set() {
    let text = "가나다 라마바";
    let glyphs = korean(text, false);
    let cands = candidates(text, &glyphs, None, Kinsoku::Hard);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    // "가나다" finds no room; the whole paragraph reaches past glyph 4 and fits 100.
    let mut measure = Unplaced { wide: 100.0, from: 4 };
    let lines = crate::composer::compose_with(&glyphs, &mut measure, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params);
    assert_eq!(lines, Some(vec![(7, false)]));
}

/// A further span beside a wrap object goes to the line set in it with the room across that line's
/// own height. A line taller than the one before it on the baseline keeps clear of an object the
/// shorter line did not reach, and moves down when the span has no room for it.
#[test]
fn a_further_span_is_measured_across_the_height_of_its_line() {
    use std::cell::Cell;
    use std::rc::Rc;
    let frame = Rect::new(0.0, 0.0, 400.0, 400.0).to_path(0.1);
    let wrap = |r: Rect| vectorcraft_doc::WrapShape {
        member_ends: Vec::new(),
        path: PathData::from_bezpath(&r.to_path(0.1)),
        wrap: vectorcraft_doc::TextWrap { offset: 0.0, invert: false },
    };
    let small = breaking::Metrics { asc: 10.0, desc: 3.0, lead: 14.0, cap: 7.0, xh: 5.0, top: 10.0, art: (0.0, 0.0) };
    // The tall line is set at the small line's leading, so it may share the small line's baseline.
    let tall = breaking::Metrics { asc: 30.0, desc: 9.0, lead: 14.0, cap: 21.0, xh: 15.0, top: 30.0, art: (0.0, 0.0) };
    // An object down the middle of the frame splits every line in two, and `above` lies right of
    // it over y 20 to 40. A small line after a baseline of 50 is set at 64, over y 54 to 67, clear
    // of `above`; a tall line in the span right of it on that baseline covers y 34 to 73.
    // The tall line starts with a word `word` wide.
    let set = |above: Rect, word: f64| {
        let regions = region::Region::cells(&frame, &LayoutOptions::default(), &[wrap(Rect::new(180.0, 0.0, 220.0, 400.0)), wrap(above)]);
        let mut pen = breaking::Pen {
            regions: Some(&regions),
            ri: 0,
            prev: Some(50.0),
            pending: 0.0,
            fb: FirstBaseline::Ascent,
            fb_min: 0.0,
            lower: 0.0,
            queued: vec![],
            above: Default::default(),
            model: LeadingModel::RomanBaseline,
            next_top: None,
            no_room_for: f64::INFINITY,
            steps_left: Rc::new(Cell::new(breaking::MAX_TOTAL_STEPS)),
            search: Default::default(),
            cap_lines: false,
        };
        let left = pen.place(small, 0.0, 0.0, 0.0);
        pen.settled(64.0, small);
        let right = pen.place(tall, 0.0, 0.0, word);
        (left, right)
    };
    let near = |got: Option<(f64, f64, f64, bool)>, want: (f64, f64, f64, bool)| {
        got.is_some_and(|g| (g.0 - want.0).abs() < 0.01 && (g.1 - want.1).abs() < 0.01 && (g.2 - want.2).abs() < 0.01 && g.3 == want.3)
    };
    // `above` covers the right end of the span: the tall line gets the part left of it.
    let (left, right) = set(Rect::new(300.0, 20.0, 400.0, 40.0), 0.0);
    assert!(near(left, (64.0, 0.0, 180.0, false)), "{left:?}");
    assert!(near(right, (64.0, 220.0, 300.0, true)), "{right:?}");
    // That part is 80 wide: a tall line that starts with a wider word goes on the next baseline.
    let (_, right) = set(Rect::new(300.0, 20.0, 400.0, 40.0), 100.0);
    assert!(near(right, (78.0, 0.0, 180.0, false)), "{right:?}");
    // `above` covers the whole span: the tall line goes on the next baseline, left of the object.
    let (left, right) = set(Rect::new(220.0, 20.0, 400.0, 40.0), 0.0);
    assert!(near(left, (64.0, 0.0, 180.0, false)), "{left:?}");
    assert!(near(right, (78.0, 0.0, 180.0, false)), "{right:?}");
    // `above` lies below the tall line: the span is as wide for it as for the small line, and it
    // takes the span whatever its first word, as a further span always did.
    let (_, right) = set(Rect::new(300.0, 300.0, 400.0, 320.0), 200.0);
    assert!(near(right, (64.0, 220.0, 400.0, true)), "{right:?}");
}

/// A further span goes only to a line whose own leading sets it no higher than the span's
/// baseline: a taller line leaves the span empty and goes on the next baseline, so its ascent does
/// not reach into the line above the band. In a cell's first band, a taller line leaves a span
/// whose baseline is above its own first baseline in the cell.
#[test]
fn a_further_span_is_left_to_a_line_its_leading_sets_there() {
    use std::cell::Cell;
    use std::rc::Rc;
    let frame = Rect::new(0.0, 0.0, 400.0, 400.0).to_path(0.1);
    let wraps = [vectorcraft_doc::WrapShape {
        member_ends: Vec::new(),
        path: PathData::from_bezpath(&Rect::new(180.0, 0.0, 220.0, 400.0).to_path(0.1)),
        wrap: vectorcraft_doc::TextWrap { offset: 0.0, invert: false },
    }];
    let regions = region::Region::cells(&frame, &LayoutOptions::default(), &wraps);
    let small = breaking::Metrics { asc: 10.0, desc: 3.0, lead: 14.0, cap: 7.0, xh: 5.0, top: 10.0, art: (0.0, 0.0) };
    let tall = breaking::Metrics { asc: 30.0, desc: 9.0, lead: 42.0, cap: 21.0, xh: 15.0, top: 30.0, art: (0.0, 0.0) };
    let set = |prev: Option<f64>, model: LeadingModel, next: breaking::Metrics| {
        let mut pen = breaking::Pen {
            regions: Some(&regions),
            ri: 0,
            prev,
            pending: 0.0,
            fb: FirstBaseline::Ascent,
            fb_min: 0.0,
            lower: 0.0,
            queued: vec![],
            above: Default::default(),
            model,
            next_top: prev.map(|b| b - small.top + small.lead),
            no_room_for: f64::INFINITY,
            steps_left: Rc::new(Cell::new(breaking::MAX_TOTAL_STEPS)),
            search: Default::default(),
            cap_lines: false,
        };
        let left = pen.place(small, 0.0, 0.0, 0.0);
        let at = left.map_or(f64::NAN, |l| l.0);
        pen.settled(at, small);
        let ok = pen.clears_above(at, next);
        (left, pen.place(next, 0.0, 0.0, 0.0), ok)
    };
    let near = |got: Option<(f64, f64, f64, bool)>, want: (f64, f64, f64, bool)| {
        got.is_some_and(|g| (g.0 - want.0).abs() < 0.01 && (g.1 - want.1).abs() < 0.01 && (g.2 - want.2).abs() < 0.01 && g.3 == want.3)
    };
    // The next baseline for the tall line after the small one at 64, and after the small one at 10.
    for (model, after_64, after_10) in [(LeadingModel::RomanBaseline, 106.0, 52.0), (LeadingModel::EmBoxTop, 98.0, 44.0)] {
        // After a line at 50, the small line is set at 64. A small line takes the span right of the
        // object on that baseline; a tall line, which its leading sets lower, goes on the next one.
        let (left, right, ok) = set(Some(50.0), model, small);
        assert!(near(left, (64.0, 0.0, 180.0, false)) && near(right, (64.0, 220.0, 400.0, true)) && ok, "{model:?}: {left:?} {right:?}");
        let (_, right, ok) = set(Some(50.0), model, tall);
        assert!(near(right, (after_64, 0.0, 180.0, false)) && !ok, "{model:?}: {right:?}");
        // The cell's first band: the small line at 10, the tall line on the next baseline.
        let (left, right, ok) = set(None, model, tall);
        assert!(near(left, (10.0, 0.0, 180.0, false)) && near(right, (after_10, 0.0, 180.0, false)) && !ok, "{model:?}: {left:?} {right:?}");
    }
}

/// The every-line composer's searches for the paragraphs of one frame share one budget: each takes
/// the lines it tried and the baseline steps it spent from it, the layout's own steps stay as they
/// were, and once the budget runs out the next paragraph's search stops (it is broken line by line).
#[test]
fn shaped_composition_searches_share_the_frame_budget() {
    use super::shaped::{Budget, Shaped};
    use std::cell::Cell;
    use std::rc::Rc;
    let text = "aa bb cc dd ee ff gg hh ii jj";
    let mut glyphs = full_width(text);
    glyphs[3].ascent = 30.0;
    let cands = candidates(text, &glyphs, None, Kinsoku::Hard);
    // 60 pt wide down to 40 pt, and 30 pt wide below.
    let frame = BezPath::from_vec(vec![
        PathEl::MoveTo((0.0, 0.0).into()),
        PathEl::LineTo((60.0, 0.0).into()),
        PathEl::LineTo((60.0, 40.0).into()),
        PathEl::LineTo((30.0, 40.0).into()),
        PathEl::LineTo((30.0, 400.0).into()),
        PathEl::LineTo((0.0, 400.0).into()),
        PathEl::ClosePath,
    ]);
    let regions = region::Region::cells(&frame, &LayoutOptions::default(), &[]);
    let para = ParaStyle::default();
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    let pen = |search: Rc<Budget>| breaking::Pen {
        regions: Some(&regions),
        ri: 0,
        prev: None,
        pending: 0.0,
        fb: FirstBaseline::Ascent,
        fb_min: 0.0,
        lower: 0.0,
        queued: vec![],
        above: Default::default(),
        model: LeadingModel::default(),
        next_top: None,
        no_room_for: f64::INFINITY,
        steps_left: Rc::new(Cell::new(breaking::MAX_TOTAL_STEPS)),
        search,
        cap_lines: false,
    };
    let compose = |pen: &breaking::Pen<'_>| {
        let mut measure = Shaped::new(&glyphs, (&[], &[]), &para, &|_| 0.0, false, false, pen);
        crate::composer::compose_with(&glyphs, &mut measure, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params)
    };
    // One paragraph's search, with room to spare.
    let one = pen(Rc::new(Budget::default()));
    let before = one.search.left();
    let lines = compose(&one);
    assert!(lines.is_some());
    let after = one.search.left();
    let (probes, steps) = (before.0 - after.0, before.1 - after.1);
    assert!(probes > 0 && steps > 0, "{probes} lines tried, {steps} steps");
    assert_eq!(one.steps_left.get(), breaking::MAX_TOTAL_STEPS, "the layout's own steps");
    // A budget of three such searches: three paragraphs are composed, the fourth is not.
    let three = pen(Rc::new(Budget::new(3 * probes, 3 * steps)));
    for k in 0..3 {
        assert_eq!(compose(&three), lines, "paragraph {k}");
    }
    assert_eq!(three.search.left(), (0, 0));
    assert_eq!(compose(&three), None, "the budget ran out");
    assert_eq!(three.search.left(), (0, 0));
    assert_eq!(three.steps_left.get(), breaking::MAX_TOTAL_STEPS, "the layout's own steps");
}

/// The lines a file laid `text` out in, ending before the bytes `ends`, checked in `frame` around
/// `wrap`: 10 pt characters on lines 12 pt apart, each as `set` changes it.
fn checked_source(
    text: &str,
    ends: &[usize],
    (frame, wrap): (Rect, &[vectorcraft_doc::WrapShape]),
    para: &ParaStyle,
    share: Option<fn(&SGlyph) -> f64>,
    set: impl Fn(&mut SGlyph),
) -> Option<Vec<(usize, bool)>> {
    let mut glyphs = full_width(text);
    for g in &mut glyphs {
        g.leading = 12.0;
        set(g);
    }
    // A word space may close by 2 pt.
    let flex: Vec<Flex> = glyphs.iter().map(|g| Flex { word: (0.0, if g.ch == ' ' { 2.0 } else { 0.0 }), ..Flex::default() }).collect();
    let regions = region::Region::cells(&frame.to_path(0.1), &LayoutOptions::default(), wrap);
    let lines = vectorcraft_doc::SourceLines { ends: ends.to_vec(), hyphens: vec![], composer_unset: false, inputs: 0 };
    let pen = source_pen(&regions);
    flow::source_breaks(&lines, &(0..text.len()), 0, &glyphs, &[], &flex, share, para, &pen)
}

fn source_pen(regions: &[region::Region]) -> breaking::Pen<'_> {
    breaking::Pen {
        regions: Some(regions),
        ri: 0,
        prev: None,
        pending: 0.0,
        fb: FirstBaseline::Ascent,
        fb_min: 0.0,
        lower: 0.0,
        queued: vec![],
        above: Default::default(),
        model: LeadingModel::default(),
        next_top: None,
        no_room_for: f64::INFINITY,
        steps_left: std::rc::Rc::new(std::cell::Cell::new(breaking::MAX_TOTAL_STEPS)),
        search: Default::default(),
        cap_lines: false,
    }
}

/// A file's line is measured as it is set: a justified one with its word spaces closed to their
/// Minimum, but not the paragraph's last, and a centred or right-aligned one without the tracking
/// after its last character.
#[test]
fn a_files_line_is_measured_as_it_is_set() {
    let room = |w: f64| (Rect::new(0.0, 0.0, w, 100.0), &[][..]);
    let justify = |justify| ParaStyle { justify, ..ParaStyle::default() };
    // `A B C` is 50 pt wide, and 46 pt with its spaces closed.
    let spaced = |w, j| checked_source("A B C D", &[6, 7], room(w), &justify(j), None, |_| ()).is_some();
    for j in [Justify::JustifyLeft, Justify::JustifyCenter, Justify::JustifyRight, Justify::JustifyAll] {
        assert!(spaced(47.0, j), "{j:?}");
        assert!(!spaced(45.0, j), "{j:?}: past the Minimum");
    }
    assert!(!spaced(47.0, Justify::Left));
    // The last line, `C D E`, isn't justified unless every line is.
    let last = |j| checked_source("A B C D E", &[4, 9], room(47.0), &justify(j), None, |_| ()).is_some();
    assert!(!last(Justify::JustifyLeft) && last(Justify::JustifyAll));
    // Each character 11 pt wide with 1 pt of tracking: `AB` is drawn 21 pt wide.
    let tracked = |j| {
        let set = |g: &mut SGlyph| (g.adv, g.tracking) = (11.0, 1.0);
        checked_source("AB CD", &[3, 5], room(21.2), &justify(j), None, set).is_some()
    };
    assert!(tracked(Justify::Center) && tracked(Justify::Right));
    assert!(!tracked(Justify::Left));
    // The half of an opening bracket that starts a line goes before a tab is measured: the tab
    // grows by it, and the line ends as far right as without it.
    let bracket = |text: &str, ends: &[usize], w| {
        let tab = vectorcraft_doc::TabStop { position: 36.0, align: Default::default(), leader: String::new(), align_on: '.' };
        let para = ParaStyle { mojikumi: Mojikumi::GyomatsuYakumonoHankaku, tabs: vec![tab], ..ParaStyle::default() };
        // Only a bracket whose glyph is an em wide in its font has a half to take off.
        let set = |g: &mut SGlyph| {
            let em = g.face.units_per_em();
            g.gid = (0..5000).find(|&gid| (g.face.advance(gid) - em).abs() <= em * 0.05).expect("a glyph an em wide in the bundled font");
        };
        checked_source(text, ends, room(w), &para, None, set).is_some()
    };
    // `「一二三四` is 45 pt wide, and `「一二` with a tab and `三四` after it 56 pt.
    assert!(bracket("「一二三四 五", &[16, 19], 45.0));
    assert!(bracket("「一二\t三四 五", &[17, 20], 56.0));
    assert!(!bracket("「一二\t三四 五", &[17, 20], 54.0));
    // Justification scales no mark that hangs past the line's end: `A B` closes from 21 to 18.9 pt.
    let scaled = |w| {
        let para = ParaStyle { burasagari: Burasagari::Forced, ..justify(Justify::JustifyLeft) };
        let text = "A B。C";
        let mut glyphs = full_width(text);
        for (g, adv) in glyphs.iter_mut().zip([10.0, 1.0, 10.0, 20.0, 10.0]) {
            (g.adv, g.leading) = (adv, 12.0);
        }
        let flex: Vec<Flex> = glyphs.iter().map(|g| Flex { glyph: (0.0, g.adv / 10.0), ..Flex::default() }).collect();
        let regions = region::Region::cells(&Rect::new(0.0, 0.0, w, 100.0).to_path(0.1), &LayoutOptions::default(), &[]);
        let lines = vectorcraft_doc::SourceLines { ends: vec![6, 7], hyphens: vec![], composer_unset: false, inputs: 0 };
        flow::source_breaks(&lines, &(0..text.len()), 0, &glyphs, &[], &flex, None, &para, &source_pen(&regions)).is_some()
    };
    assert!(scaled(19.0) && !scaled(17.0));
}

/// What hangs outside the frame takes none of a file's line's room: a full stop burasagari hangs,
/// and the punctuation Roman Hanging Punctuation does.
#[test]
fn a_files_line_leaves_out_what_hangs() {
    let room = (Rect::new(0.0, 0.0, 20.0, 100.0), &[][..]);
    for (burasagari, kept) in [(Burasagari::None, false), (Burasagari::Standard, true), (Burasagari::Forced, true)] {
        let para = ParaStyle { burasagari, ..ParaStyle::default() };
        assert_eq!(checked_source("一二。三四", &[9, 15], room, &para, None, |_| ()).is_some(), kept, "{burasagari:?}");
    }
    let para = ParaStyle::default();
    for (share, kept) in [(None, false), (Some(breaking::roman_share as fn(&SGlyph) -> f64), true)] {
        assert_eq!(checked_source("AB. CD", &[4, 6], room, &para, share, |_| ()).is_some(), kept);
    }
}

/// The line after a forced break starts below it, not in the room an object leaves beside it.
#[test]
fn a_files_line_after_a_forced_break_is_measured_below_it() {
    // 60 pt left of the object and 20 pt right of it on the first line, 100 pt on the second.
    let object = vectorcraft_doc::WrapShape {
        path: craft_geom::PathData::from_bezpath(&Rect::new(60.0, 0.0, 80.0, 9.0).to_path(0.1)),
        member_ends: vec![],
        wrap: vectorcraft_doc::TextWrap { offset: 0.0, ..Default::default() },
    };
    let frame = (Rect::new(0.0, 0.0, 100.0, 100.0), &[object][..]);
    let para = ParaStyle::default();
    assert!(checked_source("AB\u{2028}C DEFG", &[5, 11], frame, &para, None, |_| ()).is_some());
    // A line that only wraps goes on beside the object, where its first word fits.
    assert!(checked_source("AB CD C DEFG", &[6, 12], frame, &para, None, |_| ()).is_none());
}

/// Checking a file's lines takes its baseline steps from a budget of its own: the layout's and the
/// composer's search keep theirs, whether the lines suit the frame or not.
#[test]
fn checking_a_files_lines_leaves_the_layouts_steps() {
    // 20 pt wide down to 40 pt, and 50 pt wide below: the first line steps down to its room.
    let frame = BezPath::from_vec(vec![
        PathEl::MoveTo((0.0, 0.0).into()),
        PathEl::LineTo((20.0, 0.0).into()),
        PathEl::LineTo((20.0, 40.0).into()),
        PathEl::LineTo((50.0, 40.0).into()),
        PathEl::LineTo((50.0, 120.0).into()),
        PathEl::LineTo((0.0, 120.0).into()),
        PathEl::ClosePath,
    ]);
    let regions = region::Region::cells(&frame, &LayoutOptions::default(), &[]);
    let glyphs = full_width("ABCD EFGH");
    let para = ParaStyle::default();
    for ends in [vec![5, 9], vec![2, 9]] {
        let lines = vectorcraft_doc::SourceLines { ends, hyphens: vec![], composer_unset: false, inputs: 0 };
        let check = |pen: &breaking::Pen<'_>| flow::source_breaks(&lines, &(0..9), 0, &glyphs, &[], &[], None, &para, pen);
        let pen = source_pen(&regions);
        let search = pen.search.left();
        let found = super::shaped::Budget::check_source(&pen, check);
        assert_eq!((pen.steps_left.get(), pen.search.left()), (breaking::MAX_TOTAL_STEPS, search));
        // Without a budget of its own, it takes the layout's.
        assert_eq!(check(&pen), found);
        assert!(pen.steps_left.get() < breaking::MAX_TOTAL_STEPS);
    }
}

/// The every-line composer places a line where its first word fits, and measures that word by the
/// paragraph's custom Kinsoku set: with A in the set's Cannot End Line, the first word of `A BC`
/// runs past the space to the end, so the line `A` skips the frame's 20 pt top and takes the
/// 50 pt band below it. Without the set the word is `A` alone and the top holds it.
#[test]
fn shaped_first_word_uses_the_custom_kinsoku_set() {
    use super::shaped::{Budget, Shaped};
    use crate::composer::Measure;
    use std::cell::Cell;
    use std::rc::Rc;
    let text = "A BC";
    let glyphs = full_width(text);
    let set = custom_set("", "A", "", &[]);
    assert_eq!(breaking::word_width(&glyphs, 0, &[], breaking::KinsokuRules::Custom(&set), Burasagari::None), 40.0);
    assert_eq!(breaking::word_width(&glyphs, 0, &[], Kinsoku::Hard, Burasagari::None), 10.0);
    // 20 pt wide down to 40 pt, and 50 pt wide below.
    let frame = BezPath::from_vec(vec![
        PathEl::MoveTo((0.0, 0.0).into()),
        PathEl::LineTo((20.0, 0.0).into()),
        PathEl::LineTo((20.0, 40.0).into()),
        PathEl::LineTo((50.0, 40.0).into()),
        PathEl::LineTo((50.0, 120.0).into()),
        PathEl::LineTo((0.0, 120.0).into()),
        PathEl::ClosePath,
    ]);
    let regions = region::Region::cells(&frame, &LayoutOptions::default(), &[]);
    let pen = breaking::Pen {
        regions: Some(&regions),
        ri: 0,
        prev: None,
        pending: 0.0,
        fb: FirstBaseline::Ascent,
        fb_min: 0.0,
        lower: 0.0,
        queued: vec![],
        above: Default::default(),
        model: LeadingModel::default(),
        next_top: None,
        no_room_for: f64::INFINITY,
        steps_left: Rc::new(Cell::new(breaking::MAX_TOTAL_STEPS)),
        search: Rc::new(Budget::default()),
        cap_lines: false,
    };
    let first_line = |para: &ParaStyle| {
        let mut measure = Shaped::new(&glyphs, (&[], &[]), para, &|_| 0.0, false, false, &pen);
        let state = measure.first();
        measure.line(&state, 0, 1).ok().flatten().map(|(width, _)| width)
    };
    let hard = ParaStyle { kinsoku: Kinsoku::Hard, ..ParaStyle::default() };
    let custom = ParaStyle { kinsoku_set: Some(Arc::new(set)), ..hard.clone() };
    assert_eq!(first_line(&hard), Some(20.0), "the frame's top holds the word A");
    assert_eq!(first_line(&custom), Some(50.0), "the word A BC needs the band below");
}

/// A line grown glyph by glyph in the every-line composer has the room of the same line measured at
/// once, with an inline graphic that Character Alignment raises beside a larger character. The
/// composer goes on to that line, though the graphic alone reaches no higher than the line before it.
#[test]
fn a_line_grown_by_an_aligned_graphic_has_the_room_for_it() {
    use super::shaped::Shaped;
    use crate::composer::Measure;
    let mut glyphs = full_width("Abc");
    for g in &mut glyphs {
        g.leading = 100.0;
    }
    // The larger character's em is 40 pt, 30 pt more than the graphics'.
    glyphs[0].sy *= 4.0;
    let graphic = |up: f64, align: f64| crate::shape::InlineBox { art: None, xf: Affine::IDENTITY, reach: (up, 0.0), align };
    glyphs[1].inline = Some(graphic(30.0, 0.0));
    glyphs[2].inline = Some(graphic(5.0, 1.0));
    // As wide as it is far from its top.
    let frame = BezPath::from_vec(vec![
        PathEl::MoveTo((0.0, 0.0).into()),
        PathEl::LineTo((200.0, 200.0).into()),
        PathEl::LineTo((0.0, 200.0).into()),
        PathEl::ClosePath,
    ]);
    let regions = region::Region::cells(&frame, &LayoutOptions::default(), &[]);
    let mut pen = source_pen(&regions);
    pen.measure_caps(true);
    let para = ParaStyle::default();
    let width = |ends: &[usize]| {
        let mut measure = Shaped::new(&glyphs, (&[], &[]), &para, &|_| 0.0, false, false, &pen);
        let state = measure.first();
        let mut last = None;
        for &end in ends {
            last = measure.line(&state, 0, end).ok().flatten().map(|(width, _)| width);
        }
        (last.expect("a line in the frame"), measure.may_widen(&state, 0, ends[ends.len() - 1]))
    };
    let (two, goes_on) = width(&[2]);
    let (whole, _) = width(&[3]);
    let (grown, _) = width(&[2, 3]);
    assert!(goes_on, "the graphic after the line can rise above it");
    // The third glyph reaches 35 pt up on this line, 5 pt more than the second.
    assert!((two - whole - 5.0).abs() < 0.01, "{two} {whole}");
    assert!((grown - whole).abs() < 1e-9, "{grown} {whole}");
    // The larger character last: it raises the graphics already on the line.
    glyphs.swap(0, 2);
    let width = |ends: &[usize]| {
        let mut measure = Shaped::new(&glyphs, (&[], &[]), &para, &|_| 0.0, false, false, &pen);
        let state = measure.first();
        ends.iter().fold(None, |_, &end| measure.line(&state, 0, end).ok().flatten().map(|(width, _)| width))
    };
    let (grown, whole) = (width(&[2, 3]).expect("a line grown"), width(&[3]).expect("a line measured at once"));
    assert!((whole - 73.0).abs() < 0.01 && (grown - whole).abs() < 1e-9, "{grown} {whole}");
}

/// The every-line composer goes on past a line with an aligned inline graphic to a larger character,
/// which moves the graphic, when that character's em box top is the lower one: its font's em box lies
/// lower. Past a line without a graphic such a character changes nothing.
#[test]
fn a_larger_character_with_a_lower_em_box_top_still_moves_a_graphic() {
    use super::shaped::Shaped;
    use crate::composer::Measure;
    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(crate::test_fonts::height_font(true).expect("the test font builds")), 1);
    let low = db.face(crate::test_fonts::HEIGHT_FAMILY, "Regular").expect("the test face");
    low.set_ideographic_centre(-0.45);
    let mut glyphs = full_width("Abc");
    for g in &mut glyphs {
        g.leading = 100.0;
    }
    glyphs[1].inline = Some(crate::shape::InlineBox { art: None, xf: Affine::IDENTITY, reach: (30.0, 0.0), align: 1.0 });
    // An em of 40 pt whose top is 2 pt above the baseline. That of the others is 8.8 pt above it.
    glyphs[2].sy = 40.0 / low.units_per_em();
    glyphs[2].face = low;
    let frame = BezPath::from_vec(vec![
        PathEl::MoveTo((0.0, 0.0).into()),
        PathEl::LineTo((200.0, 200.0).into()),
        PathEl::LineTo((0.0, 200.0).into()),
        PathEl::ClosePath,
    ]);
    let regions = region::Region::cells(&frame, &LayoutOptions::default(), &[]);
    let mut pen = source_pen(&regions);
    pen.measure_caps(true);
    let para = ParaStyle::default();
    let line = |glyphs: &[SGlyph], end: usize| {
        let mut measure = Shaped::new(glyphs, (&[], &[]), &para, &|_| 0.0, false, false, &pen);
        let state = measure.first();
        let width = measure.line(&state, 0, end).ok().flatten().map(|(width, _)| width).expect("a line in the frame");
        (width, measure.may_widen(&state, 0, end))
    };
    let ((two, goes_on), (whole, _)) = (line(&glyphs, 2), line(&glyphs, 3));
    assert!((two - whole).abs() > 1.0, "the character moves the graphic: {two} {whole}");
    assert!(goes_on, "the line with the character has other room");
    glyphs[1].inline = None;
    assert!(!line(&glyphs, 2).1, "no graphic moves");
}

/// The glyphs of `text`, each 10 pt wide, with Korean words kept whole unless `anywhere` (Korean
/// Line Break Anywhere on).
fn korean(text: &str, anywhere: bool) -> Vec<SGlyph> {
    let mut glyphs = full_width(text);
    if !anywhere {
        crate::shape::keep_korean_words(&mut glyphs);
    }
    glyphs
}

/// Korean Line Break Anywhere off: both composers break a Korean word only at its spaces, so a
/// word that doesn't fit moves to the next line whole; on, they break between its syllables.
#[test]
fn korean_words_break_at_spaces_unless_line_break_anywhere() {
    use KinsokuShoriType::PushOutOnly;
    let text = "가나다 라마바";
    let greedy = |g: &[SGlyph], width: f64| {
        break_line(text, g, 0, width, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, PushOutOnly, false, false, &[], None).0
    };
    let ends = |g: &[SGlyph]| candidates(text, g, None, Kinsoku::Hard).iter().map(|b| b.end).collect::<Vec<_>>();
    // 50 pt holds "가나다 라" and not "가나다 라마".
    assert_eq!(greedy(&korean(text, false), 50.0), 4, "off: the line ends at the space");
    assert_eq!(greedy(&korean(text, true), 50.0), 5, "on: the line ends after 라");
    assert_eq!(ends(&korean(text, false)), [4]);
    assert_eq!(ends(&korean(text, true)), [1, 2, 4, 5, 6]);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    let off = korean(text, false);
    let cands = candidates(text, &off, None, Kinsoku::Hard);
    assert_eq!(compose(&off, &|_| 50.0, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params), Some(vec![(4, false), (7, false)]));
    // The first word is measured whole, as the line loop measures it.
    assert_eq!(breaking::word_width(&off, 0, &[], Kinsoku::Hard, Burasagari::None), 30.0);
    assert_eq!(breaking::word_width(&korean(text, true), 0, &[], Kinsoku::Hard, Burasagari::None), 10.0);
    // A word wider than the line still breaks, at the syllable that overflows.
    assert_eq!(greedy(&korean("가나다라마바", false), 25.0), 2);
    // A soft return still ends the line.
    let soft = "가나\u{2028}다라";
    assert_eq!(
        break_line(soft, &korean(soft, false), 0, 100.0, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, PushOutOnly, false, false, &[], None)
            .0,
        3
    );
}

/// Korean Line Break Anywhere off keeps the Han, kana and full-width letters of a Korean word with
/// it, lets the line break after East Asian punctuation in it (as kinsoku allows), and leaves
/// text without Hangul its own breaks. On, No Break still keeps its characters together.
#[test]
fn korean_words_keep_their_letters_and_break_after_punctuation() {
    let ends = |text: &str, anywhere: bool| candidates(text, &korean(text, anywhere), None, Kinsoku::Hard).iter().map(|b| b.end).collect::<Vec<_>>();
    assert_eq!(ends("漢字한국 ab", false), [5], "Han in a Korean word stays with it");
    assert_eq!(ends("日本語 한국어", false), [1, 2, 4], "Japanese keeps its breaks");
    assert_eq!(ends("가나。다라", false), [3], "after the full stop");
    assert_eq!(ends("「가나」다", false), [4], "after the closing bracket, not the opening one");
    assert_eq!(ends("가나ＡＢ다", false), Vec::<usize>::new(), "full-width letters stay with it");
    let text = "가나다라";
    let mut glyphs = korean(text, true);
    for g in &mut glyphs[1..3] {
        g.no_break = true;
    }
    let end = break_line(
        text,
        &glyphs,
        0,
        25.0,
        &[],
        36.0,
        0.0,
        None,
        Burasagari::None,
        Kinsoku::Hard,
        KinsokuShoriType::PushOutOnly,
        false,
        false,
        &[],
        None,
    )
    .0;
    assert_eq!(end, 1, "No Break keeps 나다 together");
}

/// Hyphenation adds no hyphen to a Korean word, even where a hyphenation exception marks one: the
/// word that overflows breaks without one, and the every-line composer is offered no hyphenated
/// break in it.
#[test]
fn korean_words_take_no_hyphen() {
    let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    let text = "가나다라";
    crate::hyphen::with_hyphenation_exceptions_for_test("가나-다라", || {
        let glyphs = korean(text, false);
        let line = break_line(
            text,
            &glyphs,
            0,
            25.0,
            &[],
            36.0,
            0.0,
            Some((&opts, 0.0)),
            Burasagari::None,
            Kinsoku::Hard,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            &[],
            None,
        );
        assert_eq!(line, (2, false));
        let breaks = candidates(text, &glyphs, Some(&opts), Kinsoku::Hard);
        assert!(breaks.is_empty(), "a Korean word has no internal break candidates");
    });
    // Nor between the Latin letters of a word that also holds Hangul.
    let text = "가나foobar";
    crate::hyphen::with_hyphenation_exceptions_for_test("가나foo-bar", || {
        let hyphens =
            |anywhere: bool| candidates(text, &korean(text, anywhere), Some(&opts), Kinsoku::Hard).iter().filter(|b| b.hyphen > 0.0).count();
        assert_eq!(hyphens(false), 0);
        assert_eq!(hyphens(true), 1, "on, the word's Latin letters hyphenate as before");
    });
}

/// The glyphs of `text`, each 10 pt wide, with its inseparable pairs kept together when `bunri`
/// (Bunri-Kinshi on).
fn pairs(text: &str, bunri: bool) -> Vec<SGlyph> {
    let mut glyphs = full_width(text);
    if bunri {
        crate::shape::keep_inseparable_pairs(text, &mut glyphs);
    }
    glyphs
}

/// Bunri-Kinshi: both composers never break inside two em dashes, two ellipses, two two-dot
/// leaders or a vertical kana repeat mark, nor inside a chain of em dashes; off, the line may break
/// between them where it could before. Unlike neighbors and characters on either side of a forced
/// line break are not a pair.
#[test]
fn bunri_kinshi_keeps_jlreq_pairs_in_both_composers() {
    use KinsokuShoriType::PushOutOnly;
    let ends = |text: &str, bunri: bool| candidates(text, &pairs(text, bunri), None, Kinsoku::Hard).iter().map(|b| b.end).collect::<Vec<_>>();
    let text = "あい——う〳〵え";
    assert_eq!(ends(text, false), [1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(ends(text, true), [1, 2, 4, 5, 7]);
    assert_eq!(ends("———あ", false), [1, 2, 3]);
    assert_eq!(ends("———あ", true), [3], "a chain stays together");
    assert_eq!(ends("あ〴〵い", true), [1, 3]);
    assert_eq!(ends("—…あ", true), ends("—…あ", false), "unlike neighbors are not a pair");
    for text in ["あ……い", "あ‥‥い"] {
        assert!(!ends(text, true).contains(&2), "{text}");
    }
    let marked = |text: &str| pairs(text, true).iter().filter(|g| g.keeps_next).count();
    assert_eq!((marked("……‥‥〳〵〴〵"), marked("—\u{2028}—"), marked("—〵"), marked("〵〳")), (4, 0, 0, 0));
    // 35 pt holds "あい—" and not "あい——".
    let greedy = |g: &[SGlyph], width: f64| {
        break_line(text, g, 0, width, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::Hard, PushOutOnly, false, false, &[], None).0
    };
    assert_eq!(greedy(&pairs(text, false), 35.0), 3, "off: the line ends between the dashes");
    assert_eq!(greedy(&pairs(text, true), 35.0), 2, "on: both dashes go to the next line");
    assert_eq!(breaking::word_width(&pairs("——あ", true), 0, &[], Kinsoku::Hard, Burasagari::None), 20.0);
    assert_eq!(breaking::word_width(&pairs("——あ", false), 0, &[], Kinsoku::Hard, Burasagari::None), 10.0);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    let on = pairs("あい——う", true);
    let cands = candidates("あい——う", &on, None, Kinsoku::Hard);
    assert_eq!(compose(&on, &|_| 35.0, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params), Some(vec![(2, false), (5, false)]));
}

/// Bunri-Kinshi: a pair wider than the line stays whole on it and the next line starts after it;
/// every Kinsoku Shori Type and both kinsoku sets leave pairs whole at every width, and each line
/// moves on. No Break and a pair next to it stay together as one run.
#[test]
fn bunri_kinshi_progresses_with_an_overlong_pair_and_no_break() {
    use KinsokuShoriType::{PushInFirst, PushOutFirst, PushOutOnly};
    let line = |text: &str, g: &[SGlyph], i: usize, width: f64, kinsoku: Kinsoku, ty: KinsokuShoriType| {
        break_line(text, g, i, width, &[], 36.0, 0.0, None, Burasagari::None, kinsoku, ty, false, false, &[], None).0
    };
    let text = "——あ";
    assert_eq!(line(text, &pairs(text, true), 0, 15.0, Kinsoku::Hard, PushOutOnly), 2, "the pair overflows the line whole");
    assert_eq!(line(text, &pairs(text, true), 2, 15.0, Kinsoku::Hard, PushOutOnly), 3);
    assert_eq!(line(text, &pairs(text, false), 0, 15.0, Kinsoku::Hard, PushOutOnly), 1);
    let text = "あい——」う〳〵」え";
    let glyphs = pairs(text, true);
    for kinsoku in [Kinsoku::Hard, Kinsoku::Soft] {
        for ty in [PushInFirst, PushOutFirst, PushOutOnly] {
            for width in (10..=90).step_by(5).map(f64::from) {
                let mut i = 0;
                while i < glyphs.len() {
                    let end = line(text, &glyphs, i, width, kinsoku, ty);
                    assert!(end > i, "{kinsoku:?} {ty:?} {width}: no progress at {i}");
                    assert!(end != 3 && end != 7, "{kinsoku:?} {ty:?} {width}: a pair split at {end}");
                    i = end;
                }
            }
        }
    }
    let text = "あ——い";
    let mut on = pairs(text, true);
    let mut off = pairs(text, false);
    for g in on[..2].iter_mut().chain(off[..2].iter_mut()) {
        g.no_break = true;
    }
    assert_eq!(line(text, &on, 0, 25.0, Kinsoku::Hard, PushOutOnly), 3, "No Break and the pair are one run");
    assert_eq!(line(text, &off, 0, 25.0, Kinsoku::Hard, PushOutOnly), 2);
    // Push In First closes each gap by up to 1 pt here: 」 needs 3.5 pt, which the four gaps give
    // and the three outside the pair do not, so on, い moves to the next line with 」.
    let text = "あ〳〵い」";
    assert_eq!(line(text, &pairs(text, false), 0, 46.5, Kinsoku::Hard, PushInFirst), 5);
    assert_eq!(line(text, &pairs(text, true), 0, 46.5, Kinsoku::Hard, PushInFirst), 3);
}

/// [`full_width`] with the ends that a word joiner or a no-break character keeps lines off marked.
fn joined(text: &str) -> Vec<SGlyph> {
    let mut glyphs = full_width(text);
    mark_joined_ends(text, 0, &mut glyphs);
    glyphs
}

/// The word joiner and the byte order mark, which has the same line breaking class.
const JOINERS: [char; 2] = ['\u{2060}', '\u{FEFF}'];

/// Where the every-line composer may end a line of `text` with Kinsoku Shori None.
fn joined_candidates(text: &str) -> Vec<usize> {
    candidates(text, &joined(text), None, Kinsoku::None).iter().map(|b| b.end).collect()
}

/// A word joiner keeps a line from ending before it and after it (UAX #14, LB11), also with spaces
/// before it. A line still ends after a space behind it, and before it after a forced line break
/// (LB4) or a zero width space and the spaces behind that (LB8).
#[test]
fn no_line_ends_next_to_a_word_joiner() {
    let none = Vec::<usize>::new();
    for joiner in JOINERS {
        for c in ['-', '/', '\u{2010}', '\u{2013}', '\u{2014}', '\u{AD}', '一', ' ', '\t'] {
            assert_eq!(joined_candidates(&format!("a{c}b")), [2], "{c:?} alone");
            assert_eq!(joined_candidates(&format!("a{c}{joiner}b")), none, "{joiner:?} after {c:?}");
            assert_eq!(joined_candidates(&format!("a{joiner}{c}b")), [3], "{joiner:?} before {c:?}");
        }
        assert_eq!(joined_candidates(&format!("one{joiner}/{joiner}other")), none, "{joiner:?} on both sides");
        assert_eq!(joined_candidates(&format!("a-{joiner} b")), [4], "{joiner:?} before a space");
        assert_eq!(joined_candidates(&format!("a-  {joiner}b")), none, "{joiner:?} after spaces");
        assert_eq!(joined_candidates(&format!("a\u{2028}{joiner}b")), [2], "{joiner:?} after a forced line break");
        assert_eq!(joined_candidates(&format!("a\u{200B}{joiner}b")), [2], "{joiner:?} after a zero width space");
        assert_eq!(joined_candidates(&format!("a\u{200B} {joiner}b")), [3], "{joiner:?} after a zero width space and a space");
    }
}

/// A no-break space, a narrow no-break space and a non-breaking hyphen keep a line from ending before
/// them (UAX #14, LB12a), except after a space or a hyphen.
#[test]
fn a_line_ends_before_a_no_break_character_only_after_a_space_or_a_hyphen() {
    for c in ['\u{A0}', '\u{202F}', '\u{2011}'] {
        for before in ['/', '\u{2013}', '\u{2014}', '一'] {
            assert_eq!(joined_candidates(&format!("a{before}{c}b")), Vec::<usize>::new(), "{c:?} after {before:?}");
        }
        for before in ['-', '\u{2010}', '\u{AD}', ' '] {
            assert_eq!(joined_candidates(&format!("a{before}{c}b")), [2], "{c:?} after {before:?}");
        }
        assert!(!joined(&format!("a-\u{0301}{c}b"))[2].joins_next, "{c:?} after a hyphen and combining mark");
        assert!(joined(&format!("a/\u{0301}{c}b"))[2].joins_next, "{c:?} after a slash and combining mark");
    }
}

/// Both composers take the characters that a word joiner or a no-break character holds together to
/// the next line, and measure them as one word. Such a word that is longer than its line breaks where
/// the line is full.
#[test]
fn both_composers_keep_joined_characters_on_one_line() {
    let end = |text: &str, width: f64| {
        let (glyphs, push_out) = (joined(text), KinsokuShoriType::PushOutOnly);
        break_line(text, &glyphs, 0, width, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::None, push_out, false, false, &[], None)
    };
    let word = |text: &str| breaking::word_width(&joined(text), 0, &[], Kinsoku::None, Burasagari::None);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    assert_eq!((end("xx a-b", 55.0), end("xx a/b", 55.0)), ((5, false), (5, false)), "nothing joined: the line is filled");
    assert_eq!((word("a-b c"), word("a/b c")), (20.0, 20.0));
    for held in ["a-\u{2060}b", "a-\u{FEFF}b", "a/\u{A0}b", "a/\u{202F}b", "a/\u{2011}b"] {
        let text = format!("xx {held}");
        assert_eq!(end(&text, 55.0), (3, false), "{held:?}: the single-line composer");
        let (glyphs, cands) = (joined(&text), candidates(&text, &joined(&text), None, Kinsoku::None));
        let lines = compose(&glyphs, &|_| 55.0, &|_| 0.0, &|_| 0.0, &cands, (&[], &[]), &params);
        assert_eq!(lines, Some(vec![(3, false), (7, false)]), "{held:?}: the every-line composer");
        assert_eq!(word(&format!("{held} c")), 40.0, "{held:?}: its width");
        assert_eq!(end(held, 35.0), (3, false), "{held:?}: longer than the line");
    }
}

/// The letters after a word joiner are a word of their own for hyphenation, in both composers.
#[test]
fn a_word_after_a_word_joiner_is_hyphenated() {
    let opts = HyphenationOptions::default();
    let english = |text: &str| {
        let mut glyphs = joined(text);
        for glyph in &mut glyphs {
            glyph.hyphen_language = crate::hyphen::Language::from_tag(None);
        }
        glyphs
    };
    let ends = |text: &str| -> Vec<(usize, bool)> {
        candidates(text, &english(text), Some(&opts), Kinsoku::None).iter().map(|b| (b.end, b.hyphen > 0.0)).collect()
    };
    let end = |text: &str, width: f64| {
        let (glyphs, hyphenate, push_out) = (english(text), Some((&opts, 0.0)), KinsokuShoriType::PushOutOnly);
        break_line(text, &glyphs, 0, width, &[], 36.0, 0.0, hyphenate, Burasagari::None, Kinsoku::None, push_out, false, false, &[], None)
    };
    assert_eq!((ends("xx-happen"), end("xx-happen", 70.0)), (vec![(3, false), (6, true)], (6, true)), "hap-pen");
    for (hyphen, joiner) in ['-', '\u{AD}'].into_iter().flat_map(|hyphen| JOINERS.map(|joiner| (hyphen, joiner))) {
        let text = format!("xx{hyphen}{joiner}happen");
        assert_eq!((ends(&text), end(&text, 80.0)), (vec![(7, true)], (7, true)), "{joiner:?} after {hyphen:?}");
    }
}

/// Burasagari hangs no mark that a word joiner follows, and no Kinsoku Shori Type pushes one in: the
/// line would end before the joiner.
#[test]
fn a_mark_before_a_word_joiner_neither_hangs_nor_is_pushed_in() {
    use KinsokuShoriType::{PushInFirst, PushOutFirst, PushOutOnly};
    let end = |text: &str, width: f64, burasagari: Burasagari, kinsoku: Kinsoku, ty: KinsokuShoriType| {
        break_line(text, &joined(text), 0, width, &[], 36.0, 0.0, None, burasagari, kinsoku, ty, false, false, &[], None).0
    };
    let full = "一二三四五六七八九十一二三四五」";
    assert_eq!(end(&format!("{full}六"), 150.0, Burasagari::None, Kinsoku::Hard, PushInFirst), 16, "」 alone is pushed in");
    for joiner in JOINERS {
        for burasagari in [Burasagari::Standard, Burasagari::Forced] {
            assert_eq!(end("一、二", 10.0, burasagari, Kinsoku::None, PushOutOnly), 2, "{burasagari:?}: 、 alone hangs");
            assert_eq!(end(&format!("一、{joiner}二"), 10.0, burasagari, Kinsoku::None, PushOutOnly), 1, "{burasagari:?} {joiner:?}");
        }
        for ty in [PushInFirst, PushOutFirst, PushOutOnly] {
            assert_eq!(end(&format!("{full}{joiner}六"), 150.0, Burasagari::None, Kinsoku::Hard, ty), 14, "{ty:?} {joiner:?}");
        }
    }
}

/// A custom Kinsoku Shori set (Type › Kinsoku Shori Settings…) with these categories.
fn custom_set(cannot_start: &str, cannot_end: &str, hanging: &str, inseparable: &[&str]) -> vectorcraft_doc::KinsokuSet {
    let mut set = vectorcraft_doc::KinsokuSet {
        name: "Custom".into(),
        cannot_start: cannot_start.chars().collect(),
        cannot_end: cannot_end.chars().collect(),
        hanging: hanging.chars().collect(),
        inseparable: inseparable.iter().map(|s| s.to_string()).collect(),
    };
    set.normalize();
    set
}

/// New Set from Hard or Soft starts with their characters: a custom set made from either breaks
/// every line where it does, in both composers, with every Kinsoku Shori Type and with and without
/// Burasagari, and keeps the same inseparable pairs with Bunri-Kinshi. One made from None is empty.
#[test]
fn a_set_made_from_hard_or_soft_breaks_lines_as_they_do() {
    use KinsokuShoriType::{PushInFirst, PushOutFirst, PushOutOnly};
    let texts = ["一二三四五六七八九十一二三四五」六", "あカッー々ャ「か」、。（雅）", "あい——う〳〵え……ｶｯｰ", "一二三四(五六)ab\u{201c}c\u{201d}。"];
    for base in [Kinsoku::Hard, Kinsoku::Soft] {
        let set = crate::shape::kinsoku_set_from(base, "From");
        let custom = breaking::KinsokuRules::Custom(&set);
        for text in texts {
            let mut built_in = full_width(text);
            crate::shape::keep_inseparable_pairs(text, &mut built_in);
            let mut own = full_width(text);
            crate::shape::keep_inseparable_sequences(text, &mut own, &set.inseparable);
            let kept = |g: &[SGlyph]| g.iter().map(|g| g.keeps_next).collect::<Vec<_>>();
            assert_eq!(kept(&built_in), kept(&own), "{base:?} {text}");
            let ends = |c: Vec<Breakpoint>| c.iter().map(|b| b.end).collect::<Vec<_>>();
            assert_eq!(ends(candidates(text, &built_in, None, base)), ends(candidates(text, &own, None, custom)), "{base:?} {text}");
            for ty in [PushInFirst, PushOutFirst, PushOutOnly] {
                for burasagari in [Burasagari::None, Burasagari::Standard] {
                    for width in (15..=160).step_by(5).map(f64::from) {
                        let at = |g: &[SGlyph], k: breaking::KinsokuRules<'_>| {
                            break_line(text, g, 0, width, &[], 36.0, 0.0, None, burasagari, k, ty, false, false, &[], None).0
                        };
                        assert_eq!(at(&built_in, base.into()), at(&own, custom), "{base:?} {ty:?} {burasagari:?} {width} {text}");
                    }
                }
            }
        }
    }
    let empty = crate::shape::kinsoku_set_from(Kinsoku::None, "Empty");
    assert!(empty.cannot_start.is_empty() && empty.cannot_end.is_empty() && empty.hanging.is_empty() && empty.inseparable.is_empty());
}

/// A custom set keeps its own Cannot Start Line characters off a line's start and its Cannot End
/// Line characters off its end, and lets every other character start or end one: here 四 never
/// starts a line and 三 never ends one, while 」, which Hard keeps off a line's start, may start
/// one with an empty set.
#[test]
fn a_custom_set_keeps_its_own_characters_off_line_ends() {
    use KinsokuShoriType::PushOutOnly;
    let end = |text: &str, width: f64, k: breaking::KinsokuRules<'_>| {
        break_line(text, &full_width(text), 0, width, &[], 36.0, 0.0, None, Burasagari::None, k, PushOutOnly, false, false, &[], None).0
    };
    let text = "一二三四五六";
    let start = custom_set("四", "", "", &[]);
    let finish = custom_set("", "三", "", &[]);
    let empty = custom_set("", "", "", &[]);
    assert_eq!(end(text, 35.0, Kinsoku::Hard.into()), 3);
    assert_eq!(end(text, 35.0, breaking::KinsokuRules::Custom(&start)), 2, "四 does not start the next line");
    assert_eq!(end(text, 35.0, breaking::KinsokuRules::Custom(&finish)), 2, "三 does not end the line");
    let bracket = "一二三」四";
    assert_eq!(end(bracket, 35.0, Kinsoku::Hard.into()), 2, "Hard keeps 」 off the next line's start");
    assert_eq!(end(bracket, 35.0, breaking::KinsokuRules::Custom(&empty)), 3, "the empty set lets 」 start it");
    // A space after 三 is not drawn at the end of the line, so a break after it would still end
    // the line with 三.
    let spaced = "一二三 四";
    assert_eq!(end(spaced, 35.0, breaking::KinsokuRules::Custom(&finish)), 2, "三 does not end the line before a space");
    assert_eq!(end(spaced, 35.0, breaking::KinsokuRules::Custom(&empty)), 4);
    let ends = candidates(text, &full_width(text), None, breaking::KinsokuRules::Custom(&start)).iter().map(|b| b.end).collect::<Vec<_>>();
    assert_eq!(ends, [1, 2, 4, 5]);
}

/// The least room a word needs ([`breaking::word_width`]) runs past spaces where kinsoku allows no
/// break after them, to the first break [`break_line`] may take: after 「 or a custom set's 三 with
/// spaces after it, and before a 」 that follows a space. Where the break after the space is
/// allowed, the word still ends before the space.
#[test]
fn word_width_runs_past_spaces_kinsoku_does_not_break_after() {
    use KinsokuShoriType::PushOutOnly;
    let finish = custom_set("", "三", "", &[]);
    let empty = custom_set("", "", "", &[]);
    for (text, k, word) in [
        ("「 四五", breaking::KinsokuRules::from(Kinsoku::Hard), 30.0),
        ("「  四五", Kinsoku::Hard.into(), 40.0),
        ("a 」二", Kinsoku::Hard.into(), 30.0),
        ("三 四五", breaking::KinsokuRules::Custom(&finish), 30.0),
        ("三 四五", breaking::KinsokuRules::Custom(&empty), 10.0),
        ("一 二三", Kinsoku::Hard.into(), 10.0),
    ] {
        let g = full_width(text);
        assert_eq!(breaking::word_width(&g, 0, &[], k, Burasagari::None), word, "{text}");
        // In a measure that wide, break_line's first line is that word, drawn without the spaces
        // at its end.
        let mut end = break_line(text, &g, 0, word, &[], 36.0, 0.0, None, Burasagari::None, k, PushOutOnly, false, false, &[], None).0;
        while end > 0 && g[end - 1].is_space() {
            end -= 1;
        }
        assert_eq!(g[..end].iter().map(|h| h.adv).sum::<f64>(), word, "{text}");
    }
    // A No Break run of spaces after 「 longer than the glyphs a word is measured over stops the
    // measure there.
    let long: String = std::iter::once('「').chain(std::iter::repeat_n(' ', 2000)).chain(['四']).collect();
    let mut g = full_width(&long);
    for h in g.iter_mut().skip(1) {
        h.no_break = true;
    }
    assert_eq!(breaking::word_width(&g, 0, &[], Kinsoku::Hard, Burasagari::None), 10240.0);
}

/// Soft and a set made from it choose the same composer: small kana and the prolonged sound mark,
/// which Soft lets start a line, do not send a paragraph that pushes in to the single-line
/// composer with either, while Hard, which keeps them off a line's start, does.
#[test]
fn soft_and_a_set_made_from_it_push_in_the_same_characters() {
    use KinsokuShoriType::{PushInFirst, PushOutOnly};
    let glyphs = full_width("あゃいーう");
    let para = |kinsoku: Kinsoku, own: bool, kinsoku_type: KinsokuShoriType| ParaStyle {
        kinsoku,
        kinsoku_set: own.then(|| Arc::new(crate::shape::kinsoku_set_from(kinsoku, "From"))),
        kinsoku_type,
        ..ParaStyle::default()
    };
    assert!(!flow::may_push_in(&para(Kinsoku::Soft, false, PushInFirst), &glyphs), "built-in Soft");
    assert!(!flow::may_push_in(&para(Kinsoku::Soft, true, PushInFirst), &glyphs), "a set made from Soft");
    assert!(flow::may_push_in(&para(Kinsoku::Hard, false, PushInFirst), &glyphs), "built-in Hard");
    assert!(flow::may_push_in(&para(Kinsoku::Hard, true, PushInFirst), &glyphs), "a set made from Hard");
    assert!(!flow::may_push_in(&para(Kinsoku::Hard, false, PushOutOnly), &glyphs), "Push Out Only");
    let bracket = full_width("あい」う");
    assert!(flow::may_push_in(&para(Kinsoku::Soft, false, PushInFirst), &bracket), "Soft keeps 」 off a line's start");
}

/// With Burasagari, a custom set hangs its own Hanging Punctuation and not the comma and full stop
/// the built-in sets hang: 、 hangs outside a full line with Hard and with a set that lists it; with
/// a set that lists only ! it starts the next line, while ! hangs.
#[test]
fn a_custom_set_hangs_its_own_hanging_punctuation() {
    use KinsokuShoriType::PushOutOnly;
    let end = |text: &str, k: breaking::KinsokuRules<'_>| {
        break_line(text, &full_width(text), 0, 30.0, &[], 36.0, 0.0, None, Burasagari::Standard, k, PushOutOnly, false, false, &[], None).0
    };
    let comma = custom_set("", "", "、", &[]);
    let bang = custom_set("", "", "!", &[]);
    assert_eq!(end("一二三、四", Kinsoku::Hard.into()), 4);
    assert_eq!(end("一二三、四", breaking::KinsokuRules::Custom(&comma)), 4, "、 hangs");
    assert_eq!(end("一二三、四", breaking::KinsokuRules::Custom(&bang)), 3, "、 does not hang");
    assert_eq!(end("一二三!四", breaking::KinsokuRules::Custom(&bang)), 4, "! hangs");
    // In a wider line where ! fits, the line still ends after it.
    let text = "一二三!四";
    let wide = |b: Burasagari| {
        break_line(
            text,
            &full_width(text),
            0,
            40.0,
            &[],
            36.0,
            0.0,
            None,
            b,
            breaking::KinsokuRules::Custom(&bang),
            PushOutOnly,
            false,
            false,
            &[],
            None,
        )
        .0
    };
    assert_eq!(wide(Burasagari::Standard), 4, "! fits and ends the line");
    assert_eq!(wide(Burasagari::None), 3, "without Burasagari ! does not hang, and no line ends after it");
    // The first word, which places a line in a frame of uneven width, ends after ! as the line may.
    let word = |b: Burasagari| breaking::word_width(&full_width("AB!CD"), 0, &[], breaking::KinsokuRules::Custom(&bang), b);
    assert_eq!(word(Burasagari::Standard), 30.0);
    assert_eq!(word(Burasagari::None), 50.0);
    // A hanging character that starts an inseparable sequence kept with Bunri-Kinshi does not hang
    // the rest of the sequence with it: the sequence goes to the next line.
    let joined = custom_set("", "", "!", &["!あ"]);
    let text = "一二三!あい";
    let mut g = full_width(text);
    crate::shape::keep_inseparable_sequences(text, &mut g, &joined.inseparable);
    let rules = breaking::KinsokuRules::Custom(&joined);
    assert_eq!(break_line(text, &g, 0, 30.0, &[], 36.0, 0.0, None, Burasagari::Standard, rules, PushOutOnly, false, false, &[], None).0, 3);
    // A hanging character drawn with two glyphs does not hang: the line's geometry hangs only one
    // glyph, so the other would stay past the measure. 三 goes to the next line with it.
    let text = "一二三、四";
    let mut g = full_width(text);
    g[3].adv = 5.0;
    g.insert(3, g[3].clone());
    assert_eq!(break_line(text, &g, 0, 30.0, &[], 36.0, 0.0, None, Burasagari::Standard, Kinsoku::Hard, PushOutOnly, false, false, &[], None).0, 2);
    let g = full_width("、!");
    assert!(breaking::hangs(&g[1], breaking::KinsokuRules::Custom(&bang)) && !breaking::hangs(&g[0], breaking::KinsokuRules::Custom(&bang)));
}

/// Bunri-Kinshi with a custom set: a line never breaks inside one of its inseparable sequences,
/// which may be longer than a pair and may overlap, and the built-in pairs are kept only when the
/// set lists them.
#[test]
fn a_custom_set_keeps_its_inseparable_sequences_on_one_line() {
    let marked = |text: &str, sequences: &[&str]| {
        let mut g = full_width(text);
        crate::shape::keep_inseparable_sequences(text, &mut g, &sequences.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        g.iter().map(|g| g.keeps_next).collect::<Vec<_>>()
    };
    assert_eq!(marked("かあいうえ", &["あいう"]), [false, true, true, false, false]);
    assert_eq!(marked("あいうえお", &["あい", "いう"]), [true, true, false, false, false], "overlapping sequences chain");
    assert_eq!(marked("あ——い", &["あい"]), [false; 4], "the built-in pairs are not kept by a set without them");
    assert_eq!(marked("", &["あい"]), Vec::<bool>::new());
    assert_eq!(marked("あいうえお", &["あい", "あいうえ"]), [true, true, true, false, false], "the longer of two sequences that start alike");
    assert_eq!(marked("あいう", &["あい", "あいか"]), [true, false, false], "the shorter where only it is found");
    // A set at the category limit whose sequences all start with one character.
    let many: Vec<String> = (0..2047u32).filter_map(|k| char::from_u32(0x4E00 + k)).map(|c| ['あ', c].iter().collect()).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).chain(["あい"]).collect();
    assert_eq!(marked("あいあ一う", &many), [true, false, true, false, false]);
    let text = "かあいうえ";
    let set = custom_set("", "", "", &["あいう"]);
    let mut g = full_width(text);
    crate::shape::keep_inseparable_sequences(text, &mut g, &set.inseparable);
    let ends = candidates(text, &g, None, breaking::KinsokuRules::Custom(&set)).iter().map(|b| b.end).collect::<Vec<_>>();
    assert_eq!(ends, [1, 4]);
}

/// Bunri-Kinshi with a custom set compares at most 15 texts with the set's sequences for each
/// character of a paragraph, however many sequences start with one character: 2048 sequences of
/// 2 characters cost one lookup at each place, 256 of 16 characters cost 15, and a sequence longer
/// than a set holds is not looked for.
#[test]
fn inseparable_sequences_cost_a_bounded_number_of_lookups() {
    let lookups = |text: &str, sequences: &[String]| {
        let mut g = full_width(text);
        crate::shape::SEQUENCE_LOOKUPS.with(|n| n.set(0));
        crate::shape::keep_inseparable_sequences(text, &mut g, sequences);
        (crate::shape::SEQUENCE_LOOKUPS.with(std::cell::Cell::get), g.iter().filter(|g| g.keeps_next).count())
    };
    // A place n characters from the paragraph's end looks up min(n, 16) - 1 texts.
    let cost = |chars: usize, longest: usize| (1..=chars).map(|n| n.min(longest) - 1).sum::<usize>();
    let text = "あ".repeat(1000);
    let pairs: Vec<String> = (0..2048u32).filter_map(|k| char::from_u32(0x4E00 + k)).map(|c| ['あ', c].iter().collect()).collect();
    assert_eq!(lookups(&text, &pairs), (999, 0));
    let long: Vec<String> = (0..256u32).filter_map(|k| char::from_u32(0x4E00 + k)).map(|c| format!("{}{c}", "あ".repeat(15))).collect();
    assert_eq!(lookups(&text, &long), (cost(1000, 16), 0));
    assert!(cost(1000, 16) <= 1000 * 15);
    let mut found = long.clone();
    found.push("あ".repeat(16));
    assert_eq!(lookups(&"あ".repeat(16), &found), (cost(16, 16), 15));
    assert_eq!(lookups(&"あ".repeat(17), &["あ".repeat(17)]), (cost(17, 16), 0), "17 characters are never found");
}

/// Justification adds no gap between two glyphs of one warichu block, whichever of them is drawn
/// first: right to left, the block's first glyph (the one that starts it) is drawn after the
/// others. Between glyphs of two blocks, the gap stays.
#[test]
fn justification_adds_no_gap_inside_a_warichu_block_drawn_right_to_left() {
    let block = |g: &mut SGlyph, start: usize, pen: f64| {
        g.wari = Some(crate::shape::Wari { start, pen, along: 0.0, across: 0.0, advance: g.adv, em: 10.0 });
    };
    // Glyph 1 is drawn first, then glyph 0, which starts the block.
    let after = [None, Some(0)];
    for (first, second) in [('א', 'ב'), ('漢', 'א')] {
        let mut glyphs = synthetic_glyphs(&[(0, 2, 10.0, first), (2, 2, 0.0, second)]);
        block(&mut glyphs[0], 0, 0.0);
        block(&mut glyphs[1], 0, 10.0);
        // Glyph 0 is drawn after glyph 1 of its block.
        let begun = [true, false];
        assert!(!flow::is_letter_gap(1, &[], (&after, &begun), 0, &glyphs, false), "{first}{second}");
        assert!(!flow::is_cjk_gap(1, &[], (&after, &begun), 0, &glyphs), "{first}{second}");
        // The same two glyphs as the first glyphs of two blocks.
        block(&mut glyphs[1], 2, 0.0);
        let begun = [false, false];
        assert!(flow::is_letter_gap(1, &[], (&after, &begun), 0, &glyphs, false), "{first}{second}");
        assert_eq!(flow::is_cjk_gap(1, &[], (&after, &begun), 0, &glyphs), first == '漢', "{first}{second}");
    }
}

/// Accepted tiny grids and stops near the numeric limit keep layout positions finite.
#[test]
fn implicit_tabs_keep_extreme_intervals_finite() {
    for (interval, x) in [(1e-308, 12.0), (f64::MIN_POSITIVE, 36.0), (1e308, 1.5e308), (36.0, 12.0)] {
        let (advance, leader) = tab_advance(&[], interval, 0.0, x, std::iter::empty());
        assert!(advance.is_finite() && advance > 0.0, "{interval}: {advance}");
        assert!((x + advance).is_finite() && x + advance > x);
        assert!(leader.is_empty());
    }
}

/// Repeated fractional default stops always move forward, including past explicit stops.
#[test]
fn implicit_tabs_advance_after_fractional_stops() {
    use vectorcraft_doc::{TabAlign, TabStop};
    for interval in [46.8, 36.0, 0.1] {
        let mut x = 0.0;
        for _ in 0..30 {
            let advance = tab_advance(&[], interval, 0.0, x, std::iter::empty()).0;
            assert!(advance > interval * 0.99, "{interval} at {x}: {advance}");
            x += advance;
        }
        let tabs = [TabStop { position: x, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
        assert!(tab_advance(&tabs, interval, 0.0, x, std::iter::empty()).0 > 0.0);
    }
}

/// Extreme implicit grids after explicit stops must not make a fitting line overflow.
#[test]
fn implicit_tabs_keep_line_break_bounds_finite() {
    use vectorcraft_doc::{TabAlign, TabStop};
    for (text, position, interval, width) in [("a\tb\tc", 12.0, 1e-308, 40.0), ("a\tb\tc\td", 1e308, 1e308, 1.6e308)] {
        let glyphs = full_width(text);
        let tabs = [TabStop { position, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
        let fits = |_: usize, _: bool| true;
        let line = break_line(
            text,
            &glyphs,
            0,
            width,
            &tabs,
            interval,
            0.0,
            None,
            Burasagari::None,
            Kinsoku::None,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            &[],
            Some(&fits),
        );
        assert_eq!(line, (glyphs.len(), false));
    }
    // At the largest finite position there is no later finite stop to emit.
    let (advance, _) = tab_advance(&[], 36.0, 0.0, f64::MAX, std::iter::empty());
    assert_eq!(advance, 0.0);
}

#[test]
fn custom_mojikumi_signed_boundary_spacing_changes_breaks() {
    let text = "一二三四";
    let glyphs = full_width(text);
    let cands = candidates(text, &glyphs, None, Kinsoku::None);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    let credits = [0.0, -8.0, 0.0, 0.0];
    let end = |width, credits: &[f64]| {
        break_line(
            text,
            &glyphs,
            0,
            width,
            &[],
            36.0,
            0.0,
            None,
            Burasagari::None,
            Kinsoku::None,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            credits,
            None,
        )
        .0
    };
    assert_eq!(end(20.0, &credits), 1);
    assert_eq!(end(30.0, &credits), 3);
    let credit = |t: usize| t.checked_sub(1).map_or(0.0, |j| credits[j]);
    let lines = compose(&glyphs, &|_| 30.0, &|_| 0.0, &credit, &cands, (&[], &[]), &params).unwrap();
    assert!(!lines.iter().any(|&(end, _)| end == 2));
    let start = |i| if i == 0 { -8.0 } else { 0.0 };
    let lines = compose(&glyphs, &|_| 20.0, &start, &|_| 0.0, &cands, (&[], &[]), &params).unwrap();
    assert_eq!(lines[0].0, 1);
}

/// A break after a space is measured without the space, which is not drawn at the end of its line,
/// and with the spacing the last character drawn has there. A break which that spacing makes too
/// wide is not taken.
#[test]
fn a_break_after_a_space_is_measured_without_the_space() {
    use KinsokuShoriType::PushOutOnly;
    let end = |text: &str, glyphs: &[SGlyph], width: f64, credits: &[f64]| {
        break_line(text, glyphs, 0, width, &[], 36.0, 0.0, None, Burasagari::None, Kinsoku::None, PushOutOnly, false, false, credits, None).0
    };
    let words = synthetic_glyphs(&[(0, 1, 10.0, 'A'), (1, 1, 5.0, ' '), (2, 1, 10.0, 'B'), (3, 1, 5.0, ' '), (4, 1, 10.0, 'C')]);
    assert_eq!(end("A B C", &words, 25.0, &[]), 4);
    assert_eq!(end("A B C", &words, 24.0, &[]), 2);
    let mut marked = words;
    marked[2].no_break = true;
    marked[3].no_break = true;
    assert_eq!(end("A B C", &marked, 25.0, &[]), 4, "a No Break run that ends in a space");

    let text = "一二 三";
    let mut glyphs = full_width(text);
    glyphs[2].adv = 5.0;
    let credits = [-10.0, -10.0, 0.0, -10.0];
    assert_eq!(end(text, &glyphs, 30.0, &credits), 3);
    assert_eq!(end(text, &glyphs, 25.0, &credits), 1);
    assert_eq!(end(text, &glyphs, 15.0, &credits), 1);
    // 一 with its own spacing is too wide, so the line ends inside the word after it, which fits.
    assert_eq!(end("一ABC", &full_width("一ABC"), 25.0, &[-20.0, 0.0, 0.0, 0.0]), 2);
    // 」 starts no line, so the only break after A is inside the run of spaces, where A has its spacing.
    let text = "一A  」";
    let (glyphs, credits, none) = (full_width(text), [0.0, -10.0], Burasagari::None);
    let ended = break_line(text, &glyphs, 0, 25.0, &[], 36.0, 0.0, None, none, Kinsoku::Hard, PushOutOnly, false, false, &credits, None);
    assert_eq!(ended.0, 1);
}

/// A word is still hyphenated when the break before it is too wide with the spacing there.
#[test]
fn a_word_after_a_break_that_does_not_fit_is_still_hyphenated() {
    use super::breaking::{CustomGap, break_line_with_mojikumi};

    let opts = HyphenationOptions::default();
    let mut glyphs = full_width("A happen");
    for glyph in &mut glyphs {
        glyph.hyphen_language = crate::hyphen::Language::from_tag(None);
    }
    let credits = [-100.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let hyphenate = Some((&opts, 0.0));
    let push_out = KinsokuShoriType::PushOutOnly;
    let ended =
        break_line("A happen", &glyphs, 0, 60.0, &[], 36.0, 0.0, hyphenate, Burasagari::None, Kinsoku::None, push_out, false, false, &credits, None);
    assert_eq!(ended, (5, true));

    // The hyphen takes the place of the whole gap after the first p, past its 2 pt advance.
    let mut glyphs = full_width("happen");
    for glyph in &mut glyphs {
        glyph.hyphen_language = crate::hyphen::Language::from_tag(None);
    }
    glyphs[2].adv = 2.0;
    let width = 17.5 + crate::shape::hyphen_glyph(&glyphs[2]).adv;
    let mut gaps = [None; 6];
    gaps[2] = Some(CustomGap { change: 5.0, shrink: 0.0 });
    let hanging = Burasagari::None;
    let ended = break_line_with_mojikumi(
        "happen",
        &glyphs,
        0,
        width,
        &[],
        36.0,
        0.0,
        hyphenate,
        hanging,
        Kinsoku::None,
        push_out,
        false,
        false,
        &[],
        None,
        &gaps,
    );
    assert_eq!(ended, (3, true));

    // The hyphenation zone is what the line leaves free as it is drawn. A's 30 pt gap goes at the
    // line's end, so the break after it leaves 80 pt, more than the 60 pt zone, and the word breaks.
    let mut glyphs = full_width("A happen");
    for glyph in &mut glyphs {
        glyph.hyphen_language = crate::hyphen::Language::from_tag(None);
    }
    glyphs[0].adv = 40.0;
    let ended = break_line_with_mojikumi(
        "A happen",
        &glyphs,
        0,
        90.0,
        &[],
        36.0,
        0.0,
        Some((&opts, 60.0)),
        hanging,
        Kinsoku::None,
        push_out,
        false,
        false,
        &[30.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        None,
        &[None; 8],
    );
    assert_eq!(ended, (5, true));
}

/// The single-line composer reads a run of spaces once, not again from each of them, with and
/// without spacing at the line's end.
#[test]
fn a_run_of_spaces_is_read_in_proportion_to_its_length() {
    let work = |spaces: usize, credit: f64| {
        let text = format!("A{}B", " ".repeat(spaces));
        let glyphs = full_width(&text);
        let credits = vec![credit; glyphs.len()];
        let before = crate::layout::layout_work();
        let (end, _) = break_line(
            &text,
            &glyphs,
            0,
            25.0,
            &[],
            36.0,
            0.0,
            None,
            Burasagari::None,
            Kinsoku::None,
            KinsokuShoriType::PushOutOnly,
            false,
            false,
            &credits,
            None,
        );
        assert_eq!(end, spaces + 1);
        crate::layout::layout_work() - before
    };
    for credit in [0.0, -1.0, 1.0] {
        let (short, long) = (work(100, credit), work(1000, credit));
        assert!(long <= short * 11, "{credit}: {short} steps, then {long} for ten times the spaces");
    }
}

#[test]
fn custom_mojikumi_fixed_pairs_do_not_supply_push_in_squeeze() {
    use super::breaking::{CustomGap, break_line_with_mojikumi};
    let text = "あい、う";
    let glyphs = full_width(text);
    let end = |shrink: &[Option<f64>]| {
        let gaps: Vec<_> = shrink.iter().map(|gap| gap.map(|shrink| CustomGap { change: 0.0, shrink })).collect();
        break_line_with_mojikumi(
            text,
            &glyphs,
            0,
            28.5,
            &[],
            36.0,
            0.0,
            None,
            Burasagari::None,
            Kinsoku::Hard,
            KinsokuShoriType::PushInFirst,
            false,
            false,
            &[],
            None,
            &gaps,
        )
        .0
    };
    assert_eq!(end(&[]), 3);
    assert_eq!(end(&[Some(0.0), Some(0.0), None, None]), 1);
    assert_eq!(end(&[Some(1.0), Some(1.0), None, None]), 3);
}

/// A hyphen from another face is as large as the type, also when the two faces have different units
/// per em.
#[test]
fn a_hyphen_from_another_face_is_set_at_the_size_of_the_type() {
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(include_bytes!("../../../../assets/fonts/Inter-Regular.ttf").to_vec());
    let font = crate::test_fonts::limited_font("Nohyphen Sans", "NohyphenSans-Regular", "A").expect("the test font builds");
    assert_eq!(db.add_font(font), 1);
    let own = db.face("Nohyphen Sans", "Regular").unwrap();
    let other = db.face("Inter", "Regular").unwrap();
    assert_eq!(other.family, "Inter");
    assert_ne!(own.units_per_em(), other.units_per_em(), "the faces have different units");
    let mut glyph = synthetic_glyphs(&[(0, 1, 10.0, 'A')]).remove(0);
    glyph.sx = 20.0 / own.units_per_em();
    glyph.sy = glyph.sx;
    glyph.face = own;
    glyph.hyphen = Some((Arc::clone(&other), other.glyph_for('-')));
    let hyphen = crate::shape::hyphen_glyph(&glyph);
    let scale = 20.0 / other.units_per_em();
    assert_eq!((hyphen.face.id(), hyphen.gid), (other.id(), other.glyph_for('-')));
    assert!((hyphen.sx - scale).abs() < 1e-12 && (hyphen.sy - scale).abs() < 1e-12, "{} {}", hyphen.sx, hyphen.sy);
    assert!((hyphen.adv - other.advance(hyphen.gid) * scale).abs() < 1e-9, "{}", hyphen.adv);
}

/// Vertical type: a hyphen after an upright letter takes a cell of its own, and no cell when no font
/// has a hyphen to draw.
#[test]
fn an_upright_hyphen_no_font_has_takes_no_cell() {
    let db = FontDb::with_font_dirs(vec![]);
    let font = crate::test_fonts::limited_font("Nohyphen Sans", "NohyphenSans-Regular", "A").expect("the test font builds");
    assert_eq!(db.add_font(font), 1);
    let other = db.face("Source Sans 3", "Regular").unwrap();
    let mut glyph = synthetic_glyphs(&[(0, 1, 10.0, 'A')]).remove(0);
    glyph.face = db.face("Nohyphen Sans", "Regular").unwrap();
    (glyph.vertical_roman, glyph.upright) = (true, true);
    let none = hyphen_glyph(&glyph);
    assert_eq!((none.gid, none.adv), (0, 0.0));
    let gid = other.glyph_for('-');
    glyph.hyphen = Some((Arc::clone(&other), gid));
    let drawn = hyphen_glyph(&glyph);
    assert_eq!(drawn.gid, gid);
    assert!(drawn.adv > other.advance(gid), "the hyphen's cell is longer than the hyphen is wide: {}", drawn.adv);
}

#[test]
fn custom_mojikumi_composer_uses_controlled_word_space_capacity() {
    use crate::composer::CustomSpacing;
    let glyphs = synthetic_glyphs(&[(0, 1, 10.0, 'A'), (1, 1, 5.0, ' '), (2, 1, 10.0, 'A')]);
    let cands = candidates("A A", &glyphs, None, Kinsoku::None);
    let flex = [Flex::default(), Flex { word: (2.0, 1.0), ..Flex::default() }, Flex::default()];
    let custom = [CustomSpacing::default(), CustomSpacing { pair: Some((0.0, 0.0)), ..CustomSpacing::default() }, CustomSpacing::default()];
    let params = Params { justify_last: true, ragged: false, tolerance: f64::INFINITY, uniform_from: 0, hyphen_limit: 0, balance: false };
    let lines = |custom: &[CustomSpacing]| compose(&glyphs, &|_| 24.5, &|_| 0.0, &|_| 0.0, &cands, (&flex, custom), &params);
    assert_eq!(lines(&[]), Some(vec![(3, false)]));
    assert_ne!(lines(&custom), Some(vec![(3, false)]));
}

/// The word that starts a line is measured with the end of a line with one glyph when it has one
/// glyph, and as any word when it has more.
#[test]
fn a_first_word_of_one_glyph_is_measured_with_its_own_end() {
    let width = |text: &str, second: f64| {
        let mut glyphs = full_width(text);
        glyphs[1].adv = second;
        breaking::first_word_width(&glyphs, 0, (&[3.0, 2.0], &[5.0, 5.0]), breaking::KinsokuRules::BuiltIn(Kinsoku::Hard), Burasagari::None)
    };
    assert_eq!(width("一二", 10.0), 5.0);
    // Kinsoku keeps the full stop with the character before it, also one that tracking leaves no advance.
    assert_eq!(width("一。", 10.0), 18.0);
    assert_eq!(width("一。", 0.0), 10.0);
}

/// The every-line composer measures a glyph alone on its line with the space that the line's end
/// takes off it there, and a glyph that ends a longer line with the space it takes off it there.
#[test]
fn the_composer_measures_a_glyph_alone_on_a_line_with_its_own_end() {
    use crate::composer::CustomSpacing;
    let glyphs = synthetic_glyphs(&[(0, 1, 20.0, 'A'), (1, 1, 5.0, ' '), (2, 1, 3.0, 'A')]);
    let cands = candidates("A A", &glyphs, None, Kinsoku::None);
    let params = Params { justify_last: false, ragged: true, tolerance: f64::INFINITY, uniform_from: 1, hyphen_limit: 0, balance: false };
    let last = CustomSpacing { alone: 5.0, ..CustomSpacing::default() };
    let custom = [CustomSpacing::default(), CustomSpacing::default(), last];
    // The last glyph has its 5 pt again at the start of a line, and is 3 pt wide there.
    let start = |i: usize| if i == 2 { -5.0 } else { 0.0 };
    let end = |t: usize| if t == 3 { 3.0 } else { 0.0 };
    let lines = |second: f64| compose(&glyphs, &|k| if k == 0 { 20.0 } else { second }, &start, &end, &cands, (&[], &custom), &params);
    assert_eq!(lines(4.0), Some(vec![(2, false), (3, false)]));
    assert_eq!(lines(2.0), None);
    // At the end of the first line it is 0 pt wide.
    let wide = compose(&glyphs, &|_| 25.0, &start, &end, &cands, (&[], &custom), &params);
    assert_eq!(wide, Some(vec![(3, false)]));
}

#[test]
fn an_empty_own_hyphen_is_not_drawn_by_the_every_line_composer() {
    let db = FontDb::with_font_dirs(vec![]);
    db.set_system_fallback(false);
    db.add_font(crate::test_fonts::empty_hyphen_font("Empty Own Dash", "EmptyOwnDash-Regular").unwrap());
    let face = db.face("Empty Own Dash", "Regular").unwrap();
    assert_ne!(face.glyph_for('-'), 0);
    assert_eq!(face.advance(face.glyph_for('-')), 0.0);
    assert!(db.outline(&face, face.glyph_for('-')).elements().is_empty());
    let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    crate::hyphen::with_hyphenation_exceptions_for_test("ab-cd", || {
        for text in ["abcd", "abcd z", "ab\u{ad}cd"] {
            let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 1.0, ch)).collect();
            let mut glyphs = synthetic_glyphs(&specs);
            for g in &mut glyphs {
                g.face = Arc::clone(&face);
            }
            let breaks = candidates(text, &glyphs, Some(&opts), Kinsoku::None);
            assert!(!breaks.is_empty(), "{text}");
            assert!(breaks.iter().all(|b| !b.drawn && b.hyphen == 0.0), "{text}");
        }
    });
}

/// A hyphen without a width whose art has only the stroke of the type counts as drawn where the
/// type after the break has a stroke, and nowhere else.
#[test]
fn a_stroke_only_hyphen_counts_as_drawn_only_in_stroked_type() {
    let db = crate::tests::svg_glyphs::stroke_only_hyphen_db("Stroke Only Dash");
    let face = db.face("Stroke Only Dash", "Regular").unwrap();
    assert_ne!(face.glyph_for('-'), 0);
    assert_eq!(face.advance(face.glyph_for('-')), 0.0);
    let layout_opts = LayoutOptions::default();
    let opts = HyphenationOptions { words_longer_than: 0, after_first: 1, before_last: 1, ..Default::default() };
    let plain = CharStyle::default();
    let black = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::BLACK);
    let stroked = CharStyle { stroke: black, stroke_width: 2.0, ..plain.clone() };
    crate::hyphen::with_hyphenation_exceptions_for_test("ab-cd", || {
        for (text, hyphenate, end) in [("abcd", Some(&opts), 2), ("ab\u{ad}cd", None, 3)] {
            let specs: Vec<_> = text.char_indices().map(|(byte, ch)| (byte, ch.len_utf8(), 1.0, ch)).collect();
            let split = text.find('c').unwrap();
            for (before, after, drawn) in [(&plain, &plain, false), (&stroked, &stroked, true), (&stroked, &plain, false), (&plain, &stroked, true)] {
                let mut glyphs = synthetic_glyphs(&specs);
                for g in &mut glyphs {
                    g.face = Arc::clone(&face);
                }
                let mut cx = Ctx {
                    on_path: false,
                    db: &db,
                    text,
                    runs: vec![(0..split, before), (split..text.len(), after)],
                    set_runs: Vec::new(),
                    inlines: vec![None, None],
                    faces: vec![std::cell::OnceCell::new(), std::cell::OnceCell::new()],
                    hyphens: HashMap::new(),
                    default: plain.clone(),
                    opts: &layout_opts,
                    vertical: false,
                    whole_widths: None,
                    source_spacing: None,
                    upright_cluster: None,
                    tcy_block: None,
                    out: TextLayout::default(),
                };
                cx.find_hyphens(hyphenate.is_some(), &mut glyphs);
                let breaks = candidates(text, &glyphs, hyphenate, Kinsoku::None);
                assert_eq!(breaks, [Breakpoint { end, hyphen: 0.0, drawn }], "{text}");
            }
        }
    });
}
