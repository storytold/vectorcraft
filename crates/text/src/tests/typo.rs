//! Typography tests: rich-text editing, caret navigation, selection, area flow, composer,
//! hyphenation, OpenType features, area type options.

use super::{LOREM, point};
use crate::*;
use craft_geom::PathData;
use kurbo::{Affine, Circle, Shape};
use vectorcraft_doc::{CharStyle, Justify, TextKind, TextRun};

fn db() -> &'static FontDb {
    FontDb::global()
}

fn style(size: f64) -> CharStyle {
    CharStyle { size, ..CharStyle::default() }
}

fn run(text: &str, size: f64) -> TextRun {
    TextRun { text: text.into(), style: style(size), inline: None }
}

#[test]
fn optical_pairs_cross_paint_runs_and_manual_and_tracking_are_independent() {
    let st = CharStyle { font_family: "JetBrains Mono".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let mut t = TextObject::point(Point::ZERO, "III", st);
    let advance = |t: &TextObject| layout(db(), t).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    let optical = advance(&t);
    let mut plain = t.clone();
    plain.runs[0].style.kerning = Some(0.0);
    let unkerned = advance(&plain);
    assert!((optical[0] - unkerned[0]).abs() > 0.1, "Optical changes the monospaced pair");
    edit::style_range(&mut t.runs, 1, 2, |s| s.fill = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::rgb(1.0, 0.0, 0.0)));
    let painted = advance(&t);
    assert!((painted[0] - optical[0]).abs() < 0.01, "paint does not interrupt Optical");
    edit::style_range(&mut t.runs, 0, 1, |s| s.kerning = Some(0.0));
    let manual = advance(&t);
    assert!((manual[0] - unkerned[0]).abs() < 0.01);
    assert!((manual[1] - optical[1]).abs() < 0.01, "the next pair remains Optical");
    edit::style_range(&mut t.runs, 0, 3, |s| s.tracking = 100.0);
    let tracked = advance(&t);
    assert!((tracked[0] - manual[0] - 10.0).abs() < 0.01);
    assert!((tracked[1] - manual[1] - 10.0).abs() < 0.01);

    for text in ["I I", "I\u{301}"] {
        let sample = TextObject::point(Point::ZERO, text, CharStyle { kerning: None, ..t.runs[0].style.clone() });
        let mut zero = sample.clone();
        zero.runs[0].style.kerning = Some(0.0);
        assert_eq!(advance(&sample), advance(&zero), "spaces and marks inside a cluster have no Optical correction");
    }
    let mut vertical = TextObject::point(Point::ZERO, "II", CharStyle { kerning: None, ..t.runs[0].style.clone() });
    vertical.vertical = true;
    let mut vertical_zero = vertical.clone();
    vertical_zero.runs[0].style.kerning = Some(0.0);
    assert_eq!(advance(&vertical), advance(&vertical_zero), "vertical type keeps a neutral correction");
    let rtl = TextObject::point(Point::ZERO, "אב", CharStyle { kerning: None, ..t.runs[0].style.clone() });
    let rtl_advances = advance(&rtl);
    assert!(rtl_advances.len() >= 2 && rtl_advances.iter().all(|v| v.is_finite()));
    let mut rtl_zero = rtl.clone();
    rtl_zero.runs[0].style.kerning = Some(0.0);
    assert!((rtl_advances[1] - advance(&rtl_zero)[1]).abs() <= 25.0, "right-to-left Optical corrections remain bounded");
    let mut rtl_manual = rtl.clone();
    edit::style_range(&mut rtl_manual.runs, 0, 2, |s| s.kerning = Some(200.0));
    let mut rtl_pair_zero = rtl.clone();
    edit::style_range(&mut rtl_pair_zero.runs, 0, 2, |s| s.kerning = Some(0.0));
    let pair_advance = |t: &TextObject| layout(db(), t).glyphs.iter().find(|g| g.byte == 0).map(|g| g.advance).unwrap();
    assert!((pair_advance(&rtl_pair_zero) - pair_advance(&rtl_zero)).abs() < 0.01, "manual zero replaces the right-to-left Optical correction");
    assert!((pair_advance(&rtl_manual) - pair_advance(&rtl_pair_zero) - 20.0).abs() < 0.01, "manual spacing changes the adjacent right-to-left pair");
}

/// At 50% Horizontal Scale the tracking adds half the space it adds at 100% (`spacing_scale`),
/// and the Optical pairs measure their gaps without it: tracked, each advance is the untracked
/// Optical one and the tracking, the corrections unchanged.
#[test]
fn optical_pairs_in_horizontally_scaled_type_measure_without_the_scaled_tracking() {
    let st = CharStyle { font_family: "JetBrains Mono".into(), size: 100.0, optical_kerning: true, h_scale: 50.0, ..CharStyle::default() };
    let advances = |st: CharStyle| layout(db(), &TextObject::point(Point::ZERO, "IIAV", st)).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    let optical = advances(st.clone());
    let unkerned = advances(CharStyle { kerning: Some(0.0), ..st.clone() });
    assert!((optical[0] - unkerned[0]).abs() > 0.1, "Optical changes the monospaced pair at 50%: {optical:?} {unkerned:?}");
    let tracked = advances(CharStyle { tracking: 100.0, ..st });
    assert_eq!(optical.len(), tracked.len());
    for (o, t) in optical.iter().zip(&tracked) {
        // 100/1000 of the 100 pt em drawn 50% wide.
        assert!((t - o - 5.0).abs() < 0.01, "{optical:?} {tracked:?}");
    }
}

#[test]
fn rtl_manual_kerning_spaces_the_character_from_the_next_in_reading_order() {
    for optical_kerning in [false, true] {
        // Reading order: alef (bytes 0..2), bet (2..4), gimel (4..6); bet carries the kerning.
        let base = CharStyle { size: 100.0, optical_kerning, ..CharStyle::default() };
        let kerned = |value: f64| {
            let mut t = TextObject::point(Point::ZERO, "אבג", base.clone());
            edit::style_range(&mut t.runs, 2, 4, |s| s.kerning = Some(value));
            layout(db(), &t)
        };
        let ink = |lay: &TextLayout, byte: usize| {
            let g = lay.glyphs.iter().find(|g| g.byte == byte).unwrap();
            assert!(g.rtl && g.gid != 0, "byte {byte} is set right to left with a glyph of its own");
            (g.xf * Point::ZERO).x
        };
        let (plain, spaced) = (kerned(0.0), kerned(200.0));
        let gap = |lay: &TextLayout, right: usize, left: usize| ink(lay, right) - ink(lay, left);
        assert!(
            (gap(&spaced, 2, 4) - gap(&plain, 2, 4) - 20.0).abs() < 0.01,
            "kerning on bet spaces it from gimel, after it in reading order (Optical: {optical_kerning})"
        );
        assert!(
            (gap(&spaced, 0, 2) - gap(&plain, 0, 2)).abs() < 0.01,
            "alef, before bet in reading order, keeps its place (Optical: {optical_kerning})"
        );
        // The caret between bet and gimel stays at gimel: the new space is on bet's side of it.
        let caret = |lay: &TextLayout| caret_position(lay, 4).0.x;
        assert!((caret(&spaced) - ink(&spaced, 4) - (caret(&plain) - ink(&plain, 4))).abs() < 0.01);
        assert!((ink(&spaced, 2) - caret(&spaced) - (ink(&plain, 2) - caret(&plain)) - 20.0).abs() < 0.01);
    }
}

#[test]
fn rtl_manual_kerning_with_whole_point_widths_keeps_the_previous_character_in_place() {
    // Reading order: alef (bytes 0..2), bet (2..4), gimel (4..6); bet carries the kerning, which
    // is a fraction of a point.
    for (system_layout, fractional_widths) in [(true, true), (false, false)] {
        for value in [3.0, 4.0, 6.0, 7.0] {
            let kerned = |value: f64| {
                let mut t = TextObject::point(Point::ZERO, "אבג", CharStyle { size: 100.0, ..CharStyle::default() });
                t.system_layout = system_layout;
                t.fractional_widths = fractional_widths;
                edit::style_range(&mut t.runs, 2, 4, |s| s.kerning = Some(value));
                layout(db(), &t)
            };
            let ink = |lay: &TextLayout, byte: usize| {
                let g = lay.glyphs.iter().find(|g| g.byte == byte).unwrap();
                assert!(g.rtl && g.gid != 0, "byte {byte} is set right to left with a glyph of its own");
                (g.xf * Point::ZERO).x
            };
            let (plain, spaced) = (kerned(0.0), kerned(value));
            let gap = |lay: &TextLayout, right: usize, left: usize| ink(lay, right) - ink(lay, left);
            assert!(
                (gap(&spaced, 0, 2) - gap(&plain, 0, 2)).abs() < 1e-9,
                "alef, before bet in reading order, keeps its place (kerning {value}, System Layout {system_layout})"
            );
            let wider = gap(&spaced, 2, 4) - gap(&plain, 2, 4);
            assert!((wider - wider.round()).abs() < 1e-9, "bet moves from gimel by whole points: {wider} (kerning {value})");
        }
    }
}

#[test]
fn rtl_manual_kerning_on_a_rotated_character_moves_it_along_the_baseline() {
    // Reading order: alef (bytes 0..2), bet (2..4), gimel (4..6); bet is turned 90 degrees and
    // carries the kerning.
    let kerned = |value: f64| {
        let mut t = TextObject::point(Point::ZERO, "אבג", CharStyle { size: 100.0, ..CharStyle::default() });
        edit::style_range(&mut t.runs, 2, 4, |s| {
            s.kerning = Some(value);
            s.rotation = 90.0;
        });
        layout(db(), &t)
    };
    let origin = |lay: &TextLayout, byte: usize| {
        let g = lay.glyphs.iter().find(|g| g.byte == byte).unwrap();
        assert!(g.rtl && g.gid != 0, "byte {byte} is set right to left with a glyph of its own");
        g.xf * Point::ZERO
    };
    let (plain, spaced) = (kerned(0.0), kerned(200.0));
    let moved = origin(&spaced, 2) - origin(&plain, 2);
    let gimel = origin(&spaced, 4) - origin(&plain, 4);
    assert!((moved.x - gimel.x - 20.0).abs() < 0.01, "kerning on the turned bet spaces it from gimel along the line: {moved:?}, {gimel:?}");
    assert!(moved.y.abs() < 0.01, "the turned bet stays on its baseline: {moved:?}");
    let alef = origin(&spaced, 0) - origin(&plain, 0);
    assert!((alef.x - moved.x).abs() < 0.01 && alef.y.abs() < 0.01, "alef keeps its place next to bet: {alef:?}");
}

#[test]
fn optical_pair_skips_an_invisible_soft_hyphen_with_an_outline() {
    use crate::test_fonts::{SOFT_HYPHEN_OUTLINE_FAMILY, soft_hyphen_outline_font};

    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(soft_hyphen_outline_font().unwrap()), 1);
    let style = CharStyle { font_family: SOFT_HYPHEN_OUTLINE_FAMILY.into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let face = db.style_face(&style).unwrap();
    assert_ne!(face.glyph_for('\u{00AD}'), 0);
    assert_eq!(face.glyph_for('\u{00AD}'), face.glyph_for('-'));
    let paired = layout(&db, &TextObject::point(Point::ZERO, "AV", style.clone()));
    let separated = layout(&db, &TextObject::point(Point::ZERO, "A\u{00AD}V", style.clone()));
    let mut manual = style;
    manual.kerning = Some(0.0);
    let plain = layout(&db, &TextObject::point(Point::ZERO, "A\u{00AD}V", manual));

    assert!((paired.glyphs[0].advance - plain.glyphs[0].advance).abs() > 0.1, "A-V has an Optical correction");
    // A keeps its uncorrected advance because neither pair across the invisible glyph is measured.
    assert!((separated.glyphs[0].advance - plain.glyphs[0].advance).abs() < 0.01);
    assert!(separated.glyphs.iter().filter(|g| g.byte == 1).all(|g| g.advance == 0.0), "the soft hyphen remains zero width if emitted");
    let v = |lay: &TextLayout| lay.glyphs.iter().find(|g| g.byte == 3).unwrap().origin.x;
    assert!((v(&separated) - v(&plain)).abs() < 0.01, "the soft hyphen adds no spacing");
}

#[test]
fn optical_pair_after_separate_combining_mark_uses_base_outline() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let advances = |text: &str, manual: bool| {
        let mut style = st.clone();
        if manual {
            style.kerning = Some(0.0);
        }
        layout(db(), &TextObject::point(Point::ZERO, text, style)).glyphs.iter().map(|g| (g.byte, g.advance)).collect::<Vec<_>>()
    };
    let plain = advances("To", false);
    let plain_zero = advances("To", true);
    let accented = advances("T\u{30d}o", false);
    let accented_zero = advances("T\u{30d}o", true);
    assert_eq!(accented.len(), 3, "the accent has its own glyph");
    assert_eq!(accented[0].0, accented[1].0, "the base and mark share a cluster");
    assert!((accented[0].1 - accented_zero[0].1).abs() < 0.01, "the base keeps its advance");
    let correction = accented[1].1 - accented_zero[1].1;
    assert!((correction - (plain[0].1 - plain_zero[0].1)).abs() < 0.01, "the marked cluster uses the base outline");
    assert!(correction.abs() > 0.1, "Optical adjusts the pair after the accent");
}

#[test]
fn optical_pair_after_rtl_separate_mark_uses_base_outline() {
    if db().face("Noto Sans Arabic", "Regular").is_none_or(|f| f.family != "Noto Sans Arabic") {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let st = CharStyle { font_family: "Noto Sans Arabic".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let shaped = |text: &str, manual: bool| {
        let mut style = st.clone();
        if manual {
            style.kerning = Some(0.0);
        }
        layout(db(), &TextObject::point(Point::ZERO, text, style)).glyphs.iter().map(|g| (g.byte, g.advance)).collect::<Vec<_>>()
    };
    let plain = shaped("بب", false);
    let plain_zero = shaped("بب", true);
    let marked = shaped("بَب", false);
    let marked_zero = shaped("بَب", true);
    let marked_cluster = marked.iter().filter(|g| g.0 == 0).collect::<Vec<_>>();
    assert_eq!(marked_cluster.len(), plain.iter().filter(|g| g.0 == 0).count() + 1, "the mark has its own glyph in the base cluster");
    assert_eq!(marked_cluster.first().unwrap().1, 0.0, "the cluster starts with a nonspacing glyph");
    assert!(marked_cluster.last().unwrap().1 > 0.0, "the base follows the mark");
    let correction = marked.iter().filter(|g| g.0 == 4).map(|g| g.1).sum::<f64>() - marked_zero.iter().filter(|g| g.0 == 4).map(|g| g.1).sum::<f64>();
    let plain_correction =
        plain.iter().filter(|g| g.0 == 2).map(|g| g.1).sum::<f64>() - plain_zero.iter().filter(|g| g.0 == 2).map(|g| g.1).sum::<f64>();
    assert!(plain_correction.abs() > 0.1, "Optical adjusts the unmarked pair");
    assert!((correction - plain_correction).abs() < 0.01, "the marked cluster uses the base outline");
}

/// Capitals with open sides (the arms of `E`, the bar of `T`, the curves of `S`) keep the font's
/// spacing under Optical instead of closing almost to touching (#12811), while diagonal capital
/// pairs still close up.
#[test]
fn optical_keeps_open_sided_capitals_at_the_fonts_spacing() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let advances = |text: &str, kerning: Option<f64>| {
        layout(db(), &TextObject::point(Point::ZERO, text, CharStyle { kerning, ..st.clone() })).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>()
    };
    for pair in ["KE", "ER", "RN", "TE", "ES", "ST", "EE", "II"] {
        let (optical, zero) = (advances(pair, None), advances(pair, Some(0.0)));
        assert!((optical[0] - zero[0]).abs() <= 2.0, "{pair} stays within 0.02 em of the font's spacing: {optical:?} {zero:?}");
    }
    for pair in ["LT", "FA"] {
        let (optical, zero) = (advances(pair, None), advances(pair, Some(0.0)));
        assert!(optical[0] < zero[0] - 1.0, "{pair} closes up: {optical:?} {zero:?}");
    }
    let (optical, zero) = (advances("KERN TEST", None), advances("KERN TEST", Some(0.0)));
    let (optical_width, zero_width) = (optical.iter().sum::<f64>(), zero.iter().sum::<f64>());
    assert!(optical_width >= zero_width * 0.99, "KERN TEST is not squeezed: {optical_width} against {zero_width}");
    let cased =
        |style: CharStyle| layout(db(), &TextObject::point(Point::ZERO, "kern test", style)).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    assert_eq!(cased(CharStyle { all_caps: true, ..st.clone() }), optical, "All Caps spaces its capitals as typed capitals");
    let full_size = CharStyle { small_caps: Some(100.0), ..st.clone() };
    assert_eq!(cased(full_size), optical, "Small Caps at full size spaces its capitals as typed capitals");
}

/// Optical spaces pairs by the face's own stem spacing (#5336): straight pairs like `nn` keep the
/// font's spacing, diagonal pairs close up, and a line of ordinary text is no narrower than it
/// is with the font's spacing and no kerning.
#[test]
fn optical_keeps_the_fonts_stem_spacing_and_closes_diagonal_pairs() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let advances = |text: &str, kerning: Option<f64>| {
        layout(db(), &TextObject::point(Point::ZERO, text, CharStyle { kerning, ..st.clone() })).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>()
    };
    let width = |text: &str, kerning: Option<f64>| advances(text, kerning).iter().sum::<f64>();
    let (optical, zero) = (advances("nn", None), advances("nn", Some(0.0)));
    assert!((optical[0] - zero[0]).abs() <= 0.11, "nn, the reference, keeps the font's spacing: {optical:?} {zero:?}");
    for pair in ["HH", "ll", "nl"] {
        let (optical, zero) = (advances(pair, None), advances(pair, Some(0.0)));
        assert!((optical[0] - zero[0]).abs() <= 3.0, "{pair} stays within 0.03 em of the font's spacing: {optical:?} {zero:?}");
    }
    for pair in ["AV", "To", "Yo"] {
        let (optical, zero) = (advances(pair, None), advances(pair, Some(0.0)));
        assert!(optical[0] < zero[0] - 1.0, "{pair} closes up: {optical:?} {zero:?}");
        assert!(optical[0] >= zero[0] - 12.0 - 0.01, "{pair} tightens by at most 0.12 em: {optical:?} {zero:?}");
    }
    for text in ["minimum", "Hamburgefonstiv", "illumination"] {
        let (optical, zero) = (width(text, None), width(text, Some(0.0)));
        assert!(optical >= zero * 0.97, "{text} is not squeezed: {optical} against {zero}");
    }
}

/// Ideographs, kana and fullwidth forms keep the font's spacing under Optical, even where their
/// outlines would be spaced (the test face draws them with Latin outlines).
#[test]
fn optical_leaves_ideographs_kana_and_fullwidth_forms_alone() {
    use crate::test_fonts::{IDEOGRAPH_OPTICAL_FAMILY, ideograph_optical_font};

    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(ideograph_optical_font().unwrap()), 1);
    let st = CharStyle { font_family: IDEOGRAPH_OPTICAL_FAMILY.into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let advances = |kerning: Option<f64>| {
        layout(&db, &TextObject::point(Point::ZERO, "日本カなＷ日", CharStyle { kerning, ..st.clone() }))
            .glyphs
            .iter()
            .map(|g| g.advance)
            .collect::<Vec<_>>()
    };
    let (optical, zero) = (advances(None), advances(Some(0.0)));
    assert_eq!(optical.len(), 6);
    assert_eq!(optical, zero, "no ideograph, kana or fullwidth pair is corrected");
}

#[test]
fn recurring_optical_pairs_have_equal_corrections() {
    let st = CharStyle { font_family: "JetBrains Mono".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let text = "II".repeat(50);
    let optical = layout(db(), &TextObject::point(Point::ZERO, &text, st.clone())).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    let zero = layout(db(), &TextObject::point(Point::ZERO, &text, CharStyle { kerning: Some(0.0), ..st }))
        .glyphs
        .iter()
        .map(|g| g.advance)
        .collect::<Vec<_>>();
    assert_eq!(optical.len(), zero.len());
    let correction = optical[0] - zero[0];
    assert!(correction.abs() > 0.1);
    for i in 1..optical.len() - 1 {
        assert_eq!(optical[i] - zero[i], correction, "pair {i} has the same correction");
    }
}

#[test]
fn metrics_pair_survives_transition_to_optical() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, ..CharStyle::default() };
    let mut text = TextObject::point(Point::ZERO, "AVl", st);
    let advances = |text: &TextObject| layout(db(), text).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    let metrics = advances(&text);
    let mut unkerned = text.clone();
    unkerned.runs[0].style.kerning = Some(0.0);
    assert!((metrics[0] - advances(&unkerned)[0]).abs() > 0.1, "the font supplies an AV pair");
    edit::style_range(&mut text.runs, 1, 3, |s| s.optical_kerning = true);
    let mixed = advances(&text);
    assert!((mixed[0] - metrics[0]).abs() < 0.01, "the metrics AV pair crosses the mode change");
    let mut optical = TextObject::point(Point::ZERO, "Vl", text.runs[1].style.clone());
    let optical_pair = advances(&optical)[0];
    optical.runs[0].style.kerning = Some(0.0);
    assert!((mixed[1] - optical_pair).abs() < 0.01, "the first Optical V keeps its next pair");
    assert!((mixed[1] - advances(&optical)[0]).abs() > 0.1, "Optical corrects the next pair");
}

/// The pair entering Optical keeps the font's kerning and the pairs after it lose it, also when
/// the Optical text is only the last two letters: their pair is spaced as it is alone.
#[test]
fn last_optical_pair_after_metrics_text_is_spaced_as_it_is_alone() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, ..CharStyle::default() };
    let advance = |text: &TextObject, at: usize| layout(db(), text).glyphs[at].advance;
    for text in ["HTo", "AVA"] {
        let pair = TextObject::point(Point::ZERO, &text[1..], CharStyle { optical_kerning: true, ..st.clone() });
        let metrics = TextObject::point(Point::ZERO, text, st.clone());
        let unkerned = TextObject::point(Point::ZERO, text, CharStyle { kerning: Some(0.0), ..st.clone() });
        assert!((advance(&metrics, 1) - advance(&unkerned, 1)).abs() > 0.1, "{text}: the font kerns the last pair");
        let mut mixed = metrics.clone();
        edit::style_range(&mut mixed.runs, 1, 3, |s| s.optical_kerning = true);
        let (alone, last) = (advance(&pair, 0), advance(&mixed, 1));
        assert!((last - alone).abs() < 0.01, "{text}: {last} after metrics text, {alone} alone");
        assert!((advance(&mixed, 0) - advance(&metrics, 0)).abs() < 0.01, "{text}: the pair entering Optical keeps the font's kerning");
        let mut last_only = metrics.clone();
        edit::style_range(&mut last_only.runs, 2, 3, |s| s.optical_kerning = true);
        assert!((advance(&last_only, 1) - advance(&metrics, 1)).abs() < 0.01, "{text}: one Optical letter keeps the font's pair before it");
    }
}

#[test]
fn manual_pair_before_optical_does_not_gain_font_kerning() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, ..CharStyle::default() };
    let mut text = TextObject::point(Point::ZERO, "AVA", st);
    edit::style_range(&mut text.runs, 1, 2, |s| s.kerning = Some(0.0));
    edit::style_range(&mut text.runs, 2, 3, |s| s.optical_kerning = true);
    let mixed = layout(db(), &text).glyphs[1].advance;
    let mut unkerned = TextObject::point(Point::ZERO, "VA", text.runs[1].style.clone());
    unkerned.runs[0].style.kerning = Some(0.0);
    let manual = layout(db(), &unkerned).glyphs[0].advance;
    assert!((mixed - manual).abs() < 0.01, "manual V keeps its unkerned pair with Optical A");
}

#[test]
fn optical_pair_uses_drawn_baseline() {
    let st = CharStyle { font_family: "JetBrains Mono".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let mut text = TextObject::point(Point::ZERO, "II", st);
    let first = |text: &TextObject| layout(db(), text).glyphs[0].advance;
    let normal = first(&text);
    edit::style_range(&mut text.runs, 1, 2, |s| s.baseline_shift = 80.0);
    let shifted = first(&text);
    assert!((shifted - normal).abs() > 0.1, "a displaced outline changes the Optical correction");
}

#[test]
fn optical_pair_skips_rotated_glyphs() {
    let st = CharStyle { font_family: "JetBrains Mono".into(), size: 100.0, optical_kerning: true, ..CharStyle::default() };
    let mut text = TextObject::point(Point::ZERO, "II", st);
    let first = |text: &TextObject| layout(db(), text).glyphs[0].advance;
    let unrotated = first(&text);
    let mut plain = text.clone();
    plain.runs[0].style.kerning = Some(0.0);
    assert!((unrotated - first(&plain)).abs() > 0.1, "the unrotated pair has an Optical correction");
    edit::style_range(&mut text.runs, 1, 2, |s| s.rotation = 20.0);
    let rotated = first(&text);
    let mut manual_zero = text.clone();
    edit::style_range(&mut manual_zero.runs, 0, 1, |s| s.kerning = Some(0.0));
    assert!((rotated - first(&manual_zero)).abs() < 0.01, "rotated pairs keep their uncorrected advance");
}

#[test]
fn optical_shaping_keeps_manual_value_on_first_run() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, optical_kerning: true, kerning: Some(0.0), ..CharStyle::default() };
    let mut text = TextObject::point(Point::ZERO, "AVA", st);
    let zero = layout(db(), &text).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    edit::style_range(&mut text.runs, 0, 1, |s| s.kerning = Some(120.0));
    let manual = layout(db(), &text).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    assert!((manual[0] - zero[0] - 12.0).abs() < 0.01, "the first run adds its manual value");
    assert!((manual[1] - zero[1]).abs() < 0.01, "the following run keeps its advance");
}

#[test]
fn ordinary_and_vertical_segments_keep_their_spacing() {
    let st = CharStyle { font_family: "Source Sans 3".into(), size: 100.0, kerning: Some(100.0), ..CharStyle::default() };
    let plain = TextObject::point(Point::ZERO, "AVA", st);
    let advances = |text: &TextObject| layout(db(), text).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    let expected = advances(&plain);
    let mut split = plain.clone();
    edit::style_range(&mut split.runs, 1, 2, |s| s.fill = vectorcraft_doc::color::Paint::solid(vectorcraft_doc::color::Color::rgb(1.0, 0.0, 0.0)));
    assert_eq!(advances(&split), expected, "a non-Optical segment keeps the same spacing across runs");

    let mut vertical = plain;
    vertical.vertical = true;
    let expected = advances(&vertical);
    edit::style_range(&mut vertical.runs, 0, 1, |s| s.kerning = Some(120.0));
    let manual = advances(&vertical);
    assert!((manual[0] - expected[0] - 2.0).abs() < 0.01, "vertical manual spacing changes only its own advance");
    edit::style_range(&mut vertical.runs, 0, 3, |s| s.optical_kerning = true);
    assert_eq!(advances(&vertical), manual, "vertical type keeps its spacing with Optical selected");
}

#[test]
fn optical_spacing_works_without_font_pair_tables() {
    use crate::test_fonts::{NO_PAIR_KERNING_FAMILY, no_pair_kerning_font};

    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(no_pair_kerning_font().unwrap()), 1);
    let st = CharStyle { font_family: NO_PAIR_KERNING_FAMILY.into(), size: 100.0, ..CharStyle::default() };
    let mut text = TextObject::point(Point::ZERO, "AV", st);
    let metrics = layout(&db, &text).glyphs[0].advance;
    text.runs[0].style.kerning = Some(0.0);
    let manual_zero = layout(&db, &text).glyphs[0].advance;
    assert!((metrics - manual_zero).abs() < 0.01, "the font has no automatic pair correction");
    text.runs[0].style.kerning = None;
    text.runs[0].style.optical_kerning = true;
    let optical = layout(&db, &text).glyphs[0].advance;
    assert!((optical - manual_zero).abs() > 0.1, "Optical uses outlines without a pair table");
}

#[test]
fn manual_pair_positions_match_under_auto_and_optical_in_both_directions() {
    use crate::test_fonts::{RIGHT_TO_LEFT_OPTICAL_FAMILY, right_to_left_optical_font};

    let db = FontDb::with_font_dirs(vec![]);
    assert_eq!(db.add_font(right_to_left_optical_font().unwrap()), 1);
    for (letters, family) in [("AV", "Source Sans 3"), ("אב", RIGHT_TO_LEFT_OPTICAL_FAMILY)] {
        let mut text = TextObject::point(Point::ZERO, letters, CharStyle { font_family: family.into(), size: 100.0, ..CharStyle::default() });
        edit::style_range(&mut text.runs, 0, letters.chars().next().unwrap().len_utf8(), |s| s.kerning = Some(200.0));
        let positions = |text: &TextObject| layout(&db, text).glyphs.iter().map(|g| (g.byte, g.origin, g.advance)).collect::<Vec<_>>();
        let auto = positions(&text);
        edit::style_range(&mut text.runs, 0, letters.len(), |s| s.optical_kerning = true);
        assert_eq!(positions(&text), auto, "{letters}: manual pair has the same positions in both modes");
    }
}

fn area_path(text: &str, st: CharStyle, frame: &BezPath, justify: Justify) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, text, st);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(frame) };
    t.xf = Affine::IDENTITY;
    t.para.justify = justify;
    t
}

fn area(text: &str, st: CharStyle, frame: Rect, justify: Justify) -> TextObject {
    area_path(text, st, &frame.to_path(0.1), justify)
}

const COPY: &str = "Typography is the craft of arranging type to make written language legible, readable and appealing when displayed. \
The arrangement of type involves selecting typefaces, point sizes, line lengths, line spacing and letter spacing, and adjusting the space \
between pairs of letters. Designers balance hyphenation against justification to produce even texture across the paragraph.";

// ---------- run editing ----------

#[test]
fn range_style_splits_runs() {
    let mut runs = vec![run("Hello brave world", 12.0)];
    edit::style_range(&mut runs, 6, 11, |s| s.size = 24.0);
    assert_eq!(runs.len(), 3);
    assert_eq!((runs[0].text.as_str(), runs[1].text.as_str(), runs[2].text.as_str()), ("Hello ", "brave", " world"));
    assert_eq!((runs[0].style.size, runs[1].style.size, runs[2].style.size), (12.0, 24.0, 12.0));
    // Restyling back merges the runs again.
    edit::style_range(&mut runs, 6, 11, |s| s.size = 12.0);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].text, "Hello brave world");
}

#[test]
fn range_style_across_run_boundaries() {
    let mut runs = vec![run("aaa", 10.0), run("bbb", 20.0), run("ccc", 30.0)];
    edit::style_range(&mut runs, 2, 7, |s| s.tracking = 50.0);
    let sizes: Vec<(String, f64, f64)> = runs.iter().map(|r| (r.text.clone(), r.style.size, r.style.tracking)).collect();
    assert_eq!(
        sizes,
        vec![("aa".into(), 10.0, 0.0), ("a".into(), 10.0, 50.0), ("bbb".into(), 20.0, 50.0), ("c".into(), 30.0, 50.0), ("cc".into(), 30.0, 0.0)]
    );
    // Reversed and out-of-range offsets are clamped.
    edit::style_range(&mut runs, 100, 0, |s| s.tracking = 0.0);
    assert!(runs.iter().all(|r| r.style.tracking == 0.0));
    assert_eq!(runs.len(), 3);
}

#[test]
fn replace_range_takes_replaced_style_and_normalizes() {
    let mut runs = vec![run("Hello ", 12.0), run("brave", 24.0), run(" world", 12.0)];
    // Typing over the big word keeps its size.
    let caret = edit::replace_range(&mut runs, 6, 11, "bold");
    assert_eq!(caret, 10);
    assert_eq!(runs[1].text, "bold");
    assert_eq!(runs[1].style.size, 24.0);
    // Inserting at a run end continues the preceding run.
    let caret = edit::replace_range(&mut runs, 10, 10, "er");
    assert_eq!((caret, runs[1].text.as_str()), (12, "bolder"));
    // Deleting a whole run merges its neighbours.
    edit::replace_range(&mut runs, 6, 12, "");
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].text, "Hello  world");
    // Deleting everything keeps one empty run with the style.
    edit::replace_range(&mut runs, 0, 100, "");
    assert_eq!(runs.len(), 1);
    assert!(runs[0].text.is_empty());
    assert_eq!(runs[0].style.size, 12.0);
}

/// Type with `text`, its paragraphs' left indents counting up from `first`.
fn indented(text: &str, first: f64) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, text, CharStyle::default());
    let styles = (0..t.paragraph_count()).map(|i| vectorcraft_doc::ParaStyle { left_indent: first + i as f64, ..Default::default() }).collect();
    t.set_paragraph_styles(styles);
    t
}

#[test]
fn a_pasted_paragraph_keeps_its_attributes_unless_it_joins_text() {
    let copied = edit::copy_range(&indented("one\ntwo\nthree", 10.0), 0, 13);
    // The target's text, the bytes replaced, does its last paragraph go on in the next frame, and
    // the indents then.
    for (text, at, continues, want) in [
        ("", 0..0, false, vec![10.0, 11.0, 12.0]),
        ("", 0..0, true, vec![10.0, 11.0, 1.0]),
        ("old", 0..3, false, vec![10.0, 11.0, 12.0]),
        ("old", 3..3, false, vec![1.0, 11.0, 12.0]),
        ("old", 0..0, false, vec![10.0, 11.0, 1.0]),
        ("old", 1..2, false, vec![1.0, 11.0, 1.0]),
        ("a\nb\nc", 0..4, false, vec![10.0, 11.0, 3.0]),
        ("a\nb\nc", 1..4, false, vec![1.0, 11.0, 3.0]),
        ("a\n\nb", 2..2, false, vec![1.0, 10.0, 11.0, 12.0, 3.0]),
    ] {
        let mut t = indented(text, 1.0);
        edit::paste_range(&mut t, at.start, at.end, &copied, continues);
        let got: Vec<f64> = t.paragraph_styles().iter().map(|p| p.left_indent).collect();
        assert_eq!(got, want, "{text:?} {at:?} {continues}");
    }
    // A word keeps its paragraph's attributes only where no other text is in the paragraph.
    let word = edit::copy_range(&indented("one\ntwo", 10.0), 4, 6);
    assert_eq!(word.paras.len(), 1);
    for (text, at, want) in [("ab", 1..1, 1.0), ("ab", 2..2, 1.0), ("", 0..0, 11.0), ("a\nbc", 0..2, 2.0), ("a\nbc", 1..2, 1.0)] {
        let mut t = indented(text, 1.0);
        edit::paste_range(&mut t, at.start, at.end, &word, false);
        assert_eq!(t.para.left_indent, want, "{text:?} at {at:?}");
    }
    // The paragraph after a copied line end is not copied with it.
    let line = edit::copy_range(&indented("one\ntwo", 10.0), 0, 4);
    let mut t = indented("", 1.0);
    edit::paste_range(&mut t, 0, 0, &line, false);
    assert_eq!(t.paragraph_styles().iter().map(|p| p.left_indent).collect::<Vec<_>>(), [10.0, 1.0]);
}

#[test]
fn copied_ruby_goes_where_its_text_is_pasted() {
    let mut source = TextObject::point(Point::ZERO, "x漢字y", CharStyle::default());
    source.ruby = vec![vectorcraft_doc::RubySpan::new(1, 7, "かんじ")];
    assert!(edit::copy_range(&source, 4, 8).ruby.is_empty(), "part of the base text takes no reading");
    let copied = edit::copy_range(&source, 1, 7);
    let mut t = TextObject::point(Point::ZERO, "abcd", CharStyle::default());
    t.ruby = vec![
        vectorcraft_doc::RubySpan::new(0, 1, "before"),
        vectorcraft_doc::RubySpan::new(1, 3, "over"),
        vectorcraft_doc::RubySpan::new(3, 4, "after"),
    ];
    edit::paste_range(&mut t, 1, 3, &copied, false);
    assert_eq!(t.plain_text(), "a漢字d");
    let ruby: Vec<_> = t.ruby.iter().map(|r| (r.start, r.end, r.text.as_str())).collect();
    assert_eq!(ruby, [(0, 1, "before"), (1, 7, "かんじ"), (7, 8, "after")]);
}

#[test]
fn copies_of_a_storys_frames_join_into_one() {
    let mut all = vectorcraft_doc::TypeFragment::default();
    // "two" goes on in the second frame; the third starts a paragraph.
    for (text, first) in [("", 1.0), ("one\ntw", 10.0), ("o\n", 20.0), ("three", 30.0)] {
        let mut t = indented(text, first);
        if text == "three" {
            t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 5, "3")];
        }
        all.append(edit::copy_range(&t, 0, usize::MAX));
    }
    assert_eq!(all.text(), "one\ntwo\nthree");
    assert_eq!(all.paras.iter().map(|p| p.left_indent).collect::<Vec<_>>(), [10.0, 11.0, 30.0]);
    assert_eq!((all.ruby[0].start, all.ruby[0].end), (8, 13));
}

/// #2119: deleting all of the text with no runs to insert (Backspace over a full selection, an IME
/// clearing its marked text) keeps the first replaced character's style, not the default one.
#[test]
fn replace_range_styled_with_nothing_keeps_the_style_of_emptied_text() {
    let mut runs = vec![run("Chair", 36.0), run(" 123", 48.0)];
    let caret = edit::replace_range_styled(&mut runs, 0, 9, &[]);
    assert_eq!(caret, 0);
    assert_eq!(runs.len(), 1);
    assert!(runs[0].text.is_empty());
    assert_eq!(runs[0].style.size, 36.0);
}

#[test]
fn replace_respects_char_boundaries_and_slices() {
    let mut runs = vec![run("héllo", 12.0)];
    // Offset 2 is inside 'é' (2 bytes): clamped back to the boundary.
    edit::replace_range(&mut runs, 2, 3, "E");
    assert_eq!(runs[0].text, "hEllo");
    let mut runs = vec![run("ab", 10.0), run("cd", 20.0)];
    let s = edit::slice_runs(&runs, 1, 3);
    assert_eq!(s.len(), 2);
    assert_eq!((s[0].text.as_str(), s[1].text.as_str()), ("b", "c"));
    let caret = edit::replace_range_styled(&mut runs, 4, 4, &s);
    assert_eq!(caret, 6);
    assert_eq!(runs.iter().map(|r| r.text.as_str()).collect::<String>(), "abcdbc");
}

#[test]
fn word_and_paragraph_navigation() {
    let s = "Hello, big world\nNext line";
    assert_eq!(edit::next_word(s, 0), 5);
    assert_eq!(edit::next_word(s, 5), 10);
    assert_eq!(edit::prev_word(s, 10), 7);
    assert_eq!(edit::prev_word(s, 7), 0);
    assert_eq!(edit::word_at(s, 8), 7..10);
    assert_eq!(edit::word_at(s, 10), 7..10, "at a word end");
    assert_eq!(edit::word_at(s, 5), 0..5, "word end wins over punctuation");
    assert_eq!(edit::word_at("x ,y", 2), 2..3, "punctuation alone");
    assert_eq!(edit::word_at(s, 6), 6..7, "spaces");
    assert_eq!(edit::paragraph_at(s, 3), 0..16);
    assert_eq!(edit::paragraph_at(s, 20), 17..26);
    assert_eq!(edit::next_char(s, 0), 1);
    assert_eq!(edit::prev_char("é", 2), 0);
    assert_eq!(edit::next_word(s, s.len()), s.len());
}

// ---------- caret navigation / selection ----------

#[test]
fn caret_up_down_keeps_column() {
    let t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 200.0, 600.0), Justify::Left);
    let l = layout(db(), &t);
    assert!(l.lines.len() > 5);
    let b = l.lines[2].start + 6;
    let (top, _) = caret_position(&l, b);
    let down = caret_vertical(&l, b, 1, top.x);
    assert_eq!(l.line_of(down), 3);
    // The caret lands on the stop of line 3 nearest the column, not on a neighbor.
    let (t2, _) = caret_position(&l, down);
    let nearest = (l.lines[3].start..=l.lines[3].end)
        .filter(|&i| COPY.is_char_boundary(i) && l.line_of(i) == 3)
        .map(|i| (caret_position(&l, i).0.x - top.x).abs())
        .fold(f64::INFINITY, f64::min);
    assert!(((t2.x - top.x).abs() - nearest).abs() < 1e-6, "{} vs {} (nearest stop {nearest} away)", t2.x, top.x);
    let up = caret_vertical(&l, down, -1, top.x);
    assert_eq!(up, b);
    assert_eq!(caret_vertical(&l, b, -10, top.x), 0);
    assert_eq!(caret_vertical(&l, b, 100, top.x), COPY.len());
}

#[test]
fn home_end_on_wrapped_lines() {
    let t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 200.0, 600.0), Justify::Left);
    let l = layout(db(), &t);
    let b = l.lines[1].start + 3;
    assert_eq!(line_home(&l, b), l.lines[1].start);
    let e = line_end_of(&l, b);
    // Before the trailing space: the caret stays on line 1.
    assert_eq!(l.line_of(e), 1);
    assert_eq!(&COPY[e..e + 1], " ");
}

#[test]
fn selection_quads_cover_lines() {
    let t = TextObject::point(Point::ZERO, "One two\nThree four", style(20.0));
    let l = layout(db(), &t);
    let q = selection_quads(&l, 4, 7);
    assert_eq!(q.len(), 1);
    let (a, _) = caret_position(&l, 4);
    let (b, _) = caret_position(&l, 7);
    assert!((q[0][0].x - a.x).abs() < 1e-6 && (q[0][1].x - b.x).abs() < 1e-6);
    // Across the paragraph break: two quads.
    let q = selection_quads(&l, 4, 12);
    assert_eq!(q.len(), 2);
    assert!(q[1][0].y > q[0][0].y);
    assert!(selection_quads(&l, 3, 3).is_empty());
}

#[test]
fn hit_testing_picks_the_right_column() {
    let text: String = COPY.repeat(3);
    let opts = LayoutOptions { columns: 2, gutter: 20.0, ..Default::default() };
    let t = area(&text, style(12.0), Rect::new(0.0, 0.0, 420.0, 200.0), Justify::Left);
    let l = layout_with(db(), &t, &opts);
    assert_eq!(l.frames.len(), 2);
    let right: Vec<&LineInfo> = l.lines.iter().filter(|li| li.x0 >= 220.0 - 1e-6).collect();
    assert!(!right.is_empty(), "text flowed into the second column");
    let r0 = right[0];
    let b = hit_byte(&l, Point::new(r0.x0 + 1.0, r0.baseline));
    assert!(b >= r0.start && b <= r0.end, "{b} not in {}..{}", r0.start, r0.end);
    for li in &l.lines {
        assert!((li.x0 >= -1e-6 && li.x1 <= 200.0 + 1e-6) || (li.x0 >= 220.0 - 1e-6 && li.x1 <= 420.0 + 1e-6), "{li:?}");
    }
}

/// Area Type Options › Text Flow (#4978): by columns (the default) the second cell is the one
/// below the first; by rows it is the one beside it.
#[test]
fn text_flow_fills_the_cells_by_columns_or_by_rows() {
    let t = area(&COPY.repeat(8), style(12.0), Rect::new(0.0, 0.0, 420.0, 300.0), Justify::Left);
    let grid = LayoutOptions { rows: 2, columns: 2, gutter: 20.0, ..Default::default() };
    for (flow, second) in [(TextFlow::Columns, (0.0, 160.0)), (TextFlow::Rows, (220.0, 0.0))] {
        let l = layout_with(db(), &t, &LayoutOptions { flow, ..grid.clone() });
        let frame = l.frames.get(1).copied().unwrap();
        assert_eq!((frame.x0, frame.y0), second, "{flow:?}");
        let line = l.lines.iter().find(|li| li.region == 1).expect("text reaches the second cell");
        assert!(line.x0 >= second.0 - 1e-6 && line.baseline >= second.1, "{flow:?}: {line:?}");
        // test-lint: allow all-unguarded the line of the second cell found above is one of them
        assert!(l.lines.iter().all(|li| l.lines.iter().all(|m| m.region >= li.region || m.start <= li.start)), "{flow:?}: text runs in cell order");
    }
    // The object's own option lays out the same way.
    let mut by_rows = t.clone();
    (by_rows.area.rows, by_rows.area.columns, by_rows.area.gutter, by_rows.area.flow) = (2, 2, 20.0, TextFlow::Rows);
    assert_eq!(layout(db(), &by_rows).frames.get(1).map(|f| (f.x0, f.y0)), Some((220.0, 0.0)));
}

/// A gutter between rows of its own: the rows are that far apart, and the columns keep the gutter.
#[test]
fn rows_can_have_a_gutter_of_their_own() {
    let mut t = area(&COPY.repeat(8), style(12.0), Rect::new(0.0, 0.0, 420.0, 300.0), Justify::Left);
    (t.area.rows, t.area.columns, t.area.gutter, t.area.row_gutter) = (2, 2, 20.0, Some(40.0));
    let cells: Vec<(f64, f64, f64, f64)> = layout(db(), &t).frames.iter().map(|f| (f.x0, f.y0, f.x1, f.y1)).collect();
    // By columns: down the first column, then the second; (300 − 40) / 2 tall, (420 − 20) / 2 wide.
    assert_eq!(cells, [(0.0, 0.0, 200.0, 130.0), (0.0, 170.0, 200.0, 300.0), (220.0, 0.0, 420.0, 130.0), (220.0, 170.0, 420.0, 300.0)]);
    // Without one, the rows take the gutter too.
    t.area.row_gutter = None;
    assert_eq!(layout(db(), &t).frames.get(1).map(|f| f.y0), Some(160.0));
}

/// A gutter so huge that a line's height no longer moves the baseline past it: the cells beyond it
/// have no room, and looking down all 10,000 of them for a line must not freeze the layout.
#[test]
fn a_gutter_too_huge_to_step_past_has_no_room_for_lines() {
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 420.0, 300.0), Justify::Left);
    (t.area.rows, t.area.row_gutter) = (2, Some(1e300));
    let l = layout(db(), &t);
    assert!(l.lines.is_empty() && l.overflow);
    (t.area.rows, t.area.columns, t.area.gutter, t.area.row_gutter) = (100, 100, 1e300, None);
    let l = layout(db(), &t);
    assert!(l.lines.is_empty() && l.overflow);
}

// ---------- area flow ----------

#[test]
fn area_flow_inside_circle_keeps_glyphs_inside() {
    let circle = Circle::new((150.0, 150.0), 120.0).to_path(0.1);
    let t = area_path(COPY, style(11.0), &circle, Justify::Left);
    let l = layout(db(), &t);
    assert!(l.lines.len() > 8);
    let inside = |p: Point| (p - Point::new(150.0, 150.0)).hypot() <= 120.0 + 0.5;
    for g in &l.glyphs {
        let li = &l.lines[g.line];
        for p in [
            Point::new(g.origin.x, li.baseline - li.ascent),
            Point::new(g.origin.x + g.advance, li.baseline - li.ascent),
            Point::new(g.origin.x, li.baseline + li.descent),
            Point::new(g.origin.x + g.advance, li.baseline + li.descent),
        ] {
            if g.outline.elements().is_empty() {
                continue;
            }
            assert!(inside(p), "glyph box corner {p:?} outside the circle (line {})", g.line);
        }
    }
    // Lines near the middle are wider than lines near the top.
    let w = |i: usize| l.lines[i].avail.1 - l.lines[i].avail.0;
    assert!(w(l.lines.len() / 2) > w(0));
}

/// In a frame that is narrow at the top, a word that doesn't fit the top lines moves down to the
/// first line wide enough for it (the lines above stay empty), with either composer. Only a word
/// wider than every line is broken.
#[test]
fn area_flow_moves_a_word_down_to_a_line_wide_enough_for_it() {
    let triangle = |base: f64, height: f64| {
        let mut p = BezPath::new();
        p.move_to((base / 2.0, 0.0));
        p.line_to((base, height));
        p.line_to((0.0, height));
        p.close_path();
        p
    };
    let text = "Wonderful extraordinary typesetting";
    for composer in [Composer::EveryLine, Composer::SingleLine] {
        let mut t = area_path(text, style(12.0), &triangle(200.0, 200.0), Justify::Left);
        t.para.composer = composer;
        let l = layout(db(), &t);
        assert!(!l.overflow, "{composer:?}");
        let lines: Vec<&str> = l.lines.iter().map(|li| text[li.start..li.end].trim_end()).collect();
        // The top lines are wide enough for "Wo" but not for "Wonderful": it starts lower.
        assert_eq!(lines.first(), Some(&"Wonderful"), "{composer:?}: {lines:?}");
        for li in &lines {
            assert!(li.split(' ').all(|w| text.split(' ').any(|word| word == w)), "{composer:?}: {lines:?}");
        }
    }
    // No line of this triangle is as wide as the word: it is still broken, and every letter is set.
    let word = "Supercalifragilisticexpialidocious";
    let l = layout(db(), &area_path(word, style(12.0), &triangle(60.0, 400.0), Justify::Left));
    assert!(!l.overflow && l.lines.len() > 1, "{:?}", line_places(&l));
}

/// Lays `t` out as [`layout`] does, on a thread of its own, and fails the test when that panics or
/// has not ended after 300 s.
fn layout_soon(t: &TextObject) -> TextLayout {
    let (tx, rx) = std::sync::mpsc::channel();
    let (t, text) = (t.clone(), t.plain_text());
    std::thread::spawn(move || tx.send(layout(db(), &t)).ok());
    rx.recv_timeout(std::time::Duration::from_secs(300)).unwrap_or_else(|e| panic!("laying out {text:?}: {e}"))
}

/// Each line's baseline, left and right edges, and byte range.
fn line_places(l: &TextLayout) -> Vec<(f64, f64, f64, usize, usize)> {
    l.lines.iter().map(|li| (li.baseline, li.x0, li.x1, li.start, li.end)).collect()
}

/// A frame or text wrap shape with a coordinate beyond a billion points either way, or one that
/// isn't finite, is left out: the frame holds no text, and the wrap shape is ignored.
#[test]
fn frames_and_wrap_shapes_beyond_a_billion_points_are_left_out() {
    // A box from x0 to x1 and from 0 to `height` whose top edge has a control point at x = `far`,
    // on the edge's own line.
    let boxed = |x0: f64, x1: f64, height: f64, far: f64| {
        let mut p = BezPath::new();
        p.move_to((x0, 0.0));
        p.curve_to((x0, 0.0), (far, 0.0), (x1, 0.0));
        p.line_to((x1, height));
        p.line_to((x0, height));
        p.close_path();
        p
    };
    let rectangle = layout(db(), &area("Hi there", style(12.0), Rect::new(0.0, 0.0, 100.0, 40.0), Justify::Left));
    let within = layout_soon(&area_path("Hi there", style(12.0), &boxed(0.0, 100.0, 40.0, 1e9), Justify::Left));
    assert_eq!(line_places(&within), line_places(&rectangle));
    let mut beyond = [8e115, 2e9, f64::INFINITY].map(|far| boxed(0.0, 100.0, 40.0, far)).to_vec();
    beyond.push(Rect::new(0.0, 0.0, 100.0, f64::NAN).to_path(0.1));
    for frame in &beyond {
        let l = layout_soon(&area_path("Hi there", style(12.0), frame, Justify::Left));
        assert!(l.lines.is_empty() && l.glyphs.is_empty() && l.overflow, "{frame:?}");
    }
    // Text wrapped around the right half of a 300 by 200 frame.
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 300.0, 200.0), Justify::Left);
    let unwrapped = layout(db(), &t);
    let mut wrapped = |path: BezPath| {
        t.wrap = vec![vectorcraft_doc::WrapShape { member_ends: Vec::new(), path: PathData::from_bezpath(&path), wrap: Default::default() }];
        layout_soon(&t)
    };
    let half = wrapped(Rect::new(150.0, 0.0, 300.0, 200.0).to_path(0.1));
    assert_ne!(line_places(&half), line_places(&unwrapped));
    assert_eq!(line_places(&wrapped(boxed(150.0, 300.0, 200.0, 1e9))), line_places(&half));
    for far in [8e115, 2e9, f64::INFINITY] {
        assert_eq!(line_places(&wrapped(boxed(150.0, 300.0, 200.0, far))), line_places(&unwrapped), "{far}");
    }
    assert_eq!(line_places(&wrapped(Rect::new(150.0, 0.0, 300.0, f64::NAN).to_path(0.1))), line_places(&unwrapped));
}

/// Area type whose frame a wrap object covers sets no line and overflows. Area type wrapped around
/// a shape of 10,000 anchors sets its lines beside the shape.
#[test]
fn a_frame_a_wrap_object_covers_overflows_and_a_complex_wrap_shape_is_laid_out() {
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 300.0, 200.0), Justify::Left);
    let mut wrapped = |path: BezPath| {
        t.wrap = vec![vectorcraft_doc::WrapShape { member_ends: Vec::new(), path: PathData::from_bezpath(&path), wrap: Default::default() }];
        layout_soon(&t)
    };
    let covered = wrapped(Rect::new(-10.0, -10.0, 310.0, 210.0).to_path(0.1));
    assert!(covered.lines.is_empty() && covered.overflow, "{:?}", line_places(&covered));
    // A zigzag between x = 150 and 160 down the frame, closed along its right half.
    let mut zigzag = BezPath::new();
    zigzag.move_to((150.0, 0.0));
    for i in 1..10_000 {
        zigzag.line_to((if i % 2 == 0 { 150.0 } else { 160.0 }, 200.0 * i as f64 / 10_000.0));
    }
    zigzag.line_to((300.0, 200.0));
    zigzag.line_to((300.0, 0.0));
    zigzag.close_path();
    let beside = wrapped(zigzag);
    assert!(!beside.lines.is_empty(), "no line was set");
    assert!(beside.lines.iter().all(|li| li.x1 <= 160.0), "{:?}", line_places(&beside));
}

/// Layout steps a line down a frame (or a row or column of one) at most 100,000 times to find room
/// for it: in a frame taller than 100,000 leads, a step is a 100,000th of the frame's height.
#[test]
fn tall_frames_are_searched_for_room_in_at_most_100000_steps() {
    // A triangle from y = -1e9 to 1e9, `base` wide at the bottom.
    let triangle = |base: f64| {
        let mut p = BezPath::new();
        p.move_to((0.0, -1e9));
        p.line_to((base / 2.0, 1e9));
        p.line_to((-base / 2.0, 1e9));
        p.close_path();
        p
    };
    // No line fits in this triangle: it is at most 0.5 pt wide, and a line needs a span wider than
    // 1 pt or its ascent, whichever is more. A lead of 0.5 pt type counts as 1 pt.
    let none = layout_soon(&area_path("Hi", style(0.5), &triangle(0.5), Justify::Left));
    assert!(none.lines.is_empty() && none.overflow);
    // This one is wide enough for 12 pt type from about y = -7.6e8 down.
    let some = layout_soon(&area_path("Hi", style(12.0), &triangle(100.0), Justify::Left));
    assert!(!some.overflow && some.lines.len() == 1);
    // At the height of the line's top, the line's left and right edges lie inside the triangle.
    let line = &some.lines[0];
    let half_width = (line.baseline - line.ascent + 1e9) / 2e9 * 50.0;
    assert!(line.x0 >= -half_width - 1e-6 && line.x1 <= half_width + 1e-6, "{line:?}");
}

/// A paragraph whose Space Before puts it 1e300 pt above a triangle frame that comes to a point at
/// its top overflows. At that height a step of one lead leaves the baseline where it is, and
/// layout takes at most 100,000 such steps.
#[test]
fn a_paragraph_spaced_far_above_its_frame_overflows() {
    let mut triangle = BezPath::new();
    triangle.move_to((0.0, 0.0));
    triangle.line_to((500.0, 1000.0));
    triangle.line_to((-500.0, 1000.0));
    triangle.close_path();
    let mut t = area_path("Hi\nthere", style(12.0), &triangle, Justify::Left);
    let far = vectorcraft_doc::ParaStyle { space_before: -1e300, ..Default::default() };
    t.set_paragraph_styles(vec![t.para.clone(), far]);
    let l = layout_soon(&t);
    assert!(l.overflow && l.lines.len() == 1, "{:?}", line_places(&l));
}

/// Type on a path whose path has a coordinate beyond a billion points either way, or one that isn't
/// finite, holds no text.
#[test]
fn type_on_a_path_beyond_a_billion_points_holds_no_text() {
    // An S-shaped curve from (0, 0) to (3s, 0) with control points (s, s) and (2s, -s).
    let on = |s: f64| {
        let mut p = BezPath::new();
        p.move_to((0.0, 0.0));
        p.curve_to((s, s), (2.0 * s, -s), (3.0 * s, 0.0));
        let mut t = TextObject::point(Point::ZERO, "On a path", style(8.0));
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&p), start: 0.0, end: None };
        t
    };
    let within = layout_soon(&on(1e9 / 3.0));
    assert!(!within.overflow && within.glyphs.len() == 9);
    for s in [1e115, 1e9, f64::INFINITY] {
        let l = layout_soon(&on(s));
        assert!(l.glyphs.is_empty() && l.overflow, "{s}");
    }
}

#[test]
fn justify_all_line_widths_equal() {
    let t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 240.0, 800.0), Justify::JustifyAll);
    let l = layout(db(), &t);
    assert!(l.lines.len() > 4);
    for li in &l.lines {
        assert!((li.x1 - li.x0 - 240.0).abs() < 1e-6, "{li:?}");
    }
}

#[test]
fn composer_lines_never_exceed_frame() {
    for (hy, composer) in [(false, Composer::EveryLine), (true, Composer::EveryLine), (false, Composer::SingleLine), (true, Composer::SingleLine)] {
        let mut t = area(&COPY.repeat(2), style(12.0), Rect::new(0.0, 0.0, 180.0, 2000.0), Justify::JustifyLeft);
        t.para.hyphenate = hy;
        let l = layout_with(db(), &t, &LayoutOptions { composer: Some(composer), ..Default::default() });
        assert!(l.lines.len() > 10);
        for (i, li) in l.lines.iter().enumerate() {
            assert!(li.x1 - li.x0 <= 180.0 + 1e-6, "{composer:?} hy={hy} line {i} too wide: {li:?}");
            assert!(li.x0 >= -1e-6);
            if i + 1 < l.lines.len() {
                assert!((li.x1 - li.x0 - 180.0).abs() < 1e-6, "{composer:?} hy={hy} justified line {i}: {li:?}");
            }
        }
        let clusters: std::collections::BTreeSet<(usize, usize)> = l.glyphs.iter().filter(|g| g.len > 0).map(|g| (g.byte, g.len)).collect();
        assert_eq!(clusters.iter().map(|c| c.1).sum::<usize>(), COPY.len() * 2, "every character placed");
    }
}

/// Every-line composition spreads the spacing more evenly than greedy breaking.
#[test]
fn every_line_composer_is_more_even() {
    let t = area(&COPY.repeat(2), style(12.0), Rect::new(0.0, 0.0, 190.0, 2000.0), Justify::JustifyLeft);
    let spread = |c: Composer| {
        let l = layout_with(db(), &t, &LayoutOptions { composer: Some(c), ..Default::default() });
        // Worst word-space stretch (space glyph advance) over all justified lines.
        let mut worst: f64 = 0.0;
        for li in &l.lines[..l.lines.len() - 1] {
            for g in &l.glyphs[li.glyph_start..li.glyph_end] {
                if COPY.as_bytes().get(g.byte % COPY.len()) == Some(&b' ') {
                    worst = worst.max(g.advance);
                }
            }
        }
        worst
    };
    let (kp, greedy) = (spread(Composer::EveryLine), spread(Composer::SingleLine));
    assert!(kp <= greedy + 1e-6, "every-line worst space {kp} vs greedy {greedy}");
}

/// Burasagari (new type's Standard) leaves Latin paragraphs to the every-line composer: only a
/// paragraph with a Japanese comma or full stop is composed line by line.
#[test]
fn burasagari_keeps_the_every_line_composer_for_latin_text() {
    // A measure where the two composers break the copy differently.
    let mut t = area(&COPY.repeat(2), style(12.0), Rect::new(0.0, 0.0, 300.0, 4000.0), Justify::JustifyLeft);
    let ends = |t: &TextObject, c: Composer| {
        let l = layout_with(db(), t, &LayoutOptions { composer: Some(c), ..Default::default() });
        l.lines.iter().map(|li| li.glyph_end).collect::<Vec<_>>()
    };
    let every_line = ends(&t, Composer::EveryLine);
    assert_ne!(every_line, ends(&t, Composer::SingleLine));
    t.para.burasagari = vectorcraft_doc::Burasagari::Standard;
    assert_eq!(ends(&t, Composer::EveryLine), every_line);
}

/// Width of `s` set on one line.
fn natural_width(s: &str, size: f64) -> f64 {
    let l = layout(db(), &TextObject::point(Point::ZERO, s, style(size)));
    l.lines[0].x1 - l.lines[0].x0
}

/// Installed fonts exercise run-language routing, source boundaries and hyphen limits end to end.
#[test]
fn indic_language_runs_hyphenate_with_both_composers() {
    let db = FontDb::global();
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
        let Some(face) = syllable.chars().next().and_then(|ch| db.face_covering(ch)).filter(|f| syllable.chars().all(|ch| f.covers(ch))) else {
            eprintln!("SKIPPED: indic hyphenation layout {tag}; no installed font covers {syllable}");
            continue;
        };
        let style = CharStyle {
            font_family: face.family.clone(),
            font_style: face.style.clone(),
            size: 12.0,
            language: Some(tag.into()),
            ..Default::default()
        };
        let prefix = layout(db, &TextObject::point(Point::ZERO, &format!("{}-", syllable.repeat(3)), style.clone()));
        let width = prefix.glyphs.iter().map(|g| g.advance).sum::<f64>() + 0.5;
        for composer in [Composer::SingleLine, Composer::EveryLine] {
            let text = syllable.repeat(20);
            let mut t = area(&text, style.clone(), Rect::new(0.0, 0.0, width, 2000.0), Justify::Left);
            t.para.composer = composer;
            t.para.hyphenate = true;
            let l = layout(db, &t);
            assert!(!l.overflow, "{tag} {composer:?}");
            assert!(hyphen_run(&l) > 0, "{tag} {composer:?}: no automatic hyphens");
            assert!(l.lines.iter().all(|line| line.end % syllable.len() == 0), "{tag} {composer:?}: split syllable");
            assert_eq!(l.lines.last().map(|line| line.end), Some(text.len()));
            t.para.hyphenation.hyphen_limit = 1;
            assert!(hyphen_run(&layout(db, &t)) <= 1, "{tag} {composer:?}: hyphen limit");
            t.runs.iter_mut().for_each(|run| run.style.language = Some("zz".into()));
            assert_eq!(hyphen_run(&layout(db, &t)), 0, "unknown language must not use Indic patterns");
        }
        eprintln!("ASSERTIONS RUN: indic hyphenation layout {tag}, {} {}", face.family, face.style);
    }
}

/// The text of each line.
fn line_texts(t: &TextObject, l: &TextLayout) -> Vec<String> {
    let text = t.plain_text();
    l.lines.iter().map(|li| text[li.start..li.end].trim_end().to_string()).collect()
}

/// Ragged text: Every-line breaks before a word that would fit, to avoid leaving a lone short
/// word on the last line (single-line keeps filling the first line). Auto alignment is ragged
/// too, in either paragraph direction: set right to left, the lines break the same and stay
/// flush right.
#[test]
fn every_line_composer_balances_ragged_lines() {
    use vectorcraft_doc::ParaDirection;
    const S: &str = "Destroy all creatures with toughness X or less.";
    let w = natural_width("Destroy all creatures with toughness X or", 12.0) + 2.0;
    assert!(w < natural_width(S, 12.0), "the sentence needs two lines");
    let cases = [
        (Justify::Left, None),
        (Justify::Center, None),
        (Justify::Right, None),
        (Justify::Auto, None),
        (Justify::Auto, Some(ParaDirection::RightToLeft)),
        (Justify::Left, Some(ParaDirection::RightToLeft)),
    ];
    for (justify, direction) in cases {
        let mut t = area(S, style(12.0), Rect::new(0.0, 0.0, w, 400.0), justify);
        t.para.direction = direction;
        t.para.composer = Composer::SingleLine;
        let greedy = line_texts(&t, &layout(db(), &t));
        assert_eq!(greedy, ["Destroy all creatures with toughness X or", "less."], "{justify:?} {direction:?}");
        t.para.composer = Composer::EveryLine;
        let every = line_texts(&t, &layout(db(), &t));
        assert_eq!(every, ["Destroy all creatures with toughness X", "or less."], "{justify:?} {direction:?}");
        // Burasagari (new type's Standard) leaves Latin text to the every-line composer.
        t.para.burasagari = vectorcraft_doc::Burasagari::Standard;
        assert_eq!(line_texts(&t, &layout(db(), &t)), every, "{justify:?} {direction:?} with burasagari");
        if (justify, direction) == (Justify::Auto, Some(ParaDirection::RightToLeft)) {
            let l = layout(db(), &t);
            assert_eq!(l.lines.len(), 2);
            assert!(l.lines.iter().all(|li| li.rtl && (li.x1 - w).abs() < 1e-6), "right to left Auto is flush right: {:?}", l.lines);
        }
        // The options override wins over the object's setting.
        let forced = layout_with(db(), &t, &LayoutOptions { composer: Some(Composer::SingleLine), ..Default::default() });
        assert_eq!(line_texts(&t, &forced), greedy);
    }
}

/// The Balanced composers set ragged lines, the last one too, closer to the same length than
/// Every-line does, with every line fitting, and in these rectangular frames in as many lines. Justified lines fill the measure
/// already: they break as Every-line breaks them.
#[test]
fn balanced_composer_evens_out_the_line_lengths() {
    const S: &str = "Destroy all creatures with toughness X or less.";
    let w = natural_width("Destroy all creatures with toughness X or", 12.0) + 2.0;
    let spread = |lines: &[String]| {
        let widths: Vec<f64> = lines.iter().map(|line| natural_width(line.trim_end(), 12.0)).collect();
        widths.iter().copied().fold(f64::NEG_INFINITY, f64::max) - widths.iter().copied().fold(f64::INFINITY, f64::min)
    };
    for (text, width) in [(S, w), (COPY, 190.0), (COPY, 310.0)] {
        for (justify, composer) in [(Justify::Left, Composer::Balanced), (Justify::Center, Composer::StandardBalanced)] {
            let mut t = area(text, style(12.0), Rect::new(0.0, 0.0, width, 4000.0), justify);
            t.para.composer = Composer::EveryLine;
            let every = line_texts(&t, &layout(db(), &t));
            t.para.composer = composer;
            let l = layout(db(), &t);
            let balanced = line_texts(&t, &l);
            assert_eq!(balanced.len(), every.len(), "as many lines: {balanced:?}");
            assert_eq!(balanced.concat().replace(' ', ""), every.concat().replace(' ', ""), "nothing is lost");
            assert!(spread(&balanced) < spread(&every), "{width}: {balanced:?} against {every:?}");
            assert_eq!(l.lines.len(), balanced.len());
            assert!(l.lines.iter().all(|line| line.x1 - line.x0 <= width + 1e-6), "every line fits");
        }
    }
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 190.0, 4000.0), Justify::JustifyLeft);
    let every = line_texts(&t, &layout(db(), &t));
    t.para.composer = Composer::Balanced;
    assert_eq!(line_texts(&t, &layout(db(), &t)), every, "justified");
}

/// Every-line evens the rag of a long ragged paragraph: the spread of the line ends is no worse
/// than greedy breaking, every line fits, and nothing is lost.
#[test]
fn every_line_composer_evens_the_rag() {
    for (width, hy) in [(150.0, false), (190.0, false), (240.0, true), (310.0, false)] {
        let mut t = area(&COPY.repeat(2), style(12.0), Rect::new(0.0, 0.0, width, 4000.0), Justify::Left);
        t.para.hyphenate = hy;
        let rag = |c: Composer| {
            let mut t = t.clone();
            t.para.composer = c;
            let l = layout(db(), &t);
            assert!(!l.overflow);
            for li in &l.lines {
                assert!(li.x1 - li.x0 <= width + 1e-6, "{c:?} {width}: line too wide {li:?}");
            }
            let clusters: std::collections::BTreeSet<(usize, usize)> = l.glyphs.iter().filter(|g| g.len > 0).map(|g| (g.byte, g.len)).collect();
            assert_eq!(clusters.iter().map(|c| c.1).sum::<usize>(), COPY.len() * 2, "every character placed");
            // Leftover space of all lines but the last: its sum of squares (how ragged) and the
            // sum of squared differences between neighbours (how jagged).
            let slack: Vec<f64> = l.lines[..l.lines.len() - 1].iter().map(|li| width - (li.x1 - li.x0)).collect();
            let jag: f64 = slack.windows(2).map(|p| (p[0] - p[1]).powi(2)).sum();
            (slack.iter().map(|s| s * s).sum::<f64>(), jag, l.lines.len())
        };
        let ((kp, kp_jag, kp_lines), (greedy, greedy_jag, greedy_lines)) = (rag(Composer::EveryLine), rag(Composer::SingleLine));
        assert!(kp <= greedy + 1e-6, "{width}: every-line rag {kp} vs greedy {greedy}");
        assert!(kp_jag <= greedy_jag + 1e-6, "{width}: every-line jag {kp_jag} vs greedy {greedy_jag}");
        assert!(kp_lines <= greedy_lines + 1, "{width}: {kp_lines} lines vs {greedy_lines}");
    }
}

/// Single-line breaking is the greedy breaker: each line takes as many words as fit.
#[test]
fn single_line_composer_is_greedy() {
    let width = 190.0;
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, width, 2000.0), Justify::Left);
    t.para.composer = Composer::SingleLine;
    let l = layout(db(), &t);
    let lines = line_texts(&t, &l);
    for pair in lines.windows(2) {
        let next_word = pair[1].split(' ').next().unwrap();
        assert!(natural_width(&format!("{} {next_word}", pair[0]), 12.0) > width - 1e-6, "{pair:?}");
    }
}

#[test]
fn hyphenation_rules() {
    assert_eq!(hyphen::hyphenate_word("typography"), "typo-gra-phy");
    assert_eq!(hyphen::hyphenate_word("happen"), "hap-pen");
    assert_eq!(hyphen::hyphenate_word("hyphenation"), "hyphe-na-tion");
    assert!(hyphen::hyphen_points("short").is_empty());
    assert!(hyphen::hyphen_points("NASAJPL").is_empty(), "all caps stay whole");
    assert!(hyphen::hyphen_points("abc123def").is_empty());
    for w in ["justification", "arrangement", "paragraph", "legible"] {
        let h = hyphen::hyphenate_word(w);
        for part in h.split('-') {
            assert!(part.chars().count() >= 2, "{h}");
        }
        let pts = hyphen::hyphen_points(w);
        assert!(pts.iter().all(|&p| p >= hyphen::MIN_BEFORE && p <= w.chars().count() - hyphen::MIN_AFTER), "{w}: {pts:?}");
    }
}

/// #394: each run hyphenates in its own language. English breaks words, a language without break
/// points doesn't, and text saved without a language breaks as it always did.
#[test]
fn each_run_hyphenates_in_its_own_language() {
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    let frame = Rect::new(0.0, 0.0, 120.0, 600.0);
    let hyphens = |language: Option<&str>| {
        let st = CharStyle { language: language.map(str::to_string), ..style(14.0) };
        let mut t = area(text, st, frame, Justify::Left);
        t.para.hyphenate = true;
        layout(db(), &t).glyphs.iter().filter(|g| g.len == 0).count()
    };
    let saved_without_one = hyphens(None);
    assert!(saved_without_one > 0, "some words hyphenated");
    assert_eq!(hyphens(Some("en-GB")), saved_without_one);
    assert_eq!(hyphens(Some("sv")), 0, "Swedish has no break points");
    assert_eq!(hyphens(Some("ru")), 0, "English words in a Russian run are not hyphenated as English");
    assert_eq!(hyphens(Some("x-from-a-file")), 0, "a tag that isn't known has no hyphenation");

    // both in one paragraph: the English run breaks and the Swedish one doesn't
    let mut t = area(&format!("{text} {text}"), style(14.0), frame, Justify::Left);
    t.para.hyphenate = true;
    edit::style_range(&mut t.runs, text.len(), 2 * text.len() + 1, |s| s.language = Some("sv".into()));
    let l = layout(db(), &t);
    let at: Vec<usize> = l.glyphs.iter().filter(|g| g.len == 0).map(|g| g.byte).collect();
    assert!(!at.is_empty() && at.iter().all(|b| *b < text.len()), "hyphens only in the English run: {at:?}");
}

/// A justified Russian paragraph in a narrow frame breaks its long words at the Russian rules'
/// points with either composer, and not at all with Hyphenate off.
#[test]
fn a_russian_run_hyphenates_at_russian_break_points() {
    breaks_at_the_languages_points("ru-RU", "Государственное законодательство регулирует достопримечательности.");
}

/// So does a paragraph in each language with bundled patterns, whose long word is wider than the
/// frame.
#[test]
fn bundled_language_runs_hyphenate_with_both_composers() {
    for (language, text) in [
        ("fr", "Les mots anticonstitutionnellement longs."),
        ("es", "Una electroencefalografista internacional."),
        ("nl", "De arbeidsongeschiktheidsverzekering betaalt."),
        ("da", "En speciallægepraksisplanlægning begynder."),
        ("fi", "Se kansainvälistymissuunnitelma alkaa."),
        ("et", "Uus raamatukoguhoidjatele mõeldud."),
        ("lt", "Tai nebeprisikiškiakopūsteliaujantiesiems skirta."),
        ("sk", "Pri najneobhospodarovávateľnejšieho poli."),
        ("sl", "Iz najneprilagodljivejšega kraja."),
        ("el", "Το ηλεκτροεγκεφαλογράφημα τελείωσε."),
        ("uk", "Ця електроенцефалографія почалася."),
    ] {
        breaks_at_the_languages_points(language, text);
    }
}

fn breaks_at_the_languages_points(language: &str, text: &str) {
    let frame = Rect::new(0.0, 0.0, 120.0, 600.0);
    let st = CharStyle { language: Some(language.into()), ..style(14.0) };
    for composer in [Composer::EveryLine, Composer::SingleLine] {
        let mut t = area(text, st.clone(), frame, Justify::JustifyLeft);
        t.para.composer = composer;
        t.para.hyphenate = true;
        let l = layout(db(), &t);
        let at: Vec<usize> = l.glyphs.iter().filter(|g| g.len == 0).map(|g| g.byte).collect();
        assert!(!at.is_empty(), "{language} {composer:?}: some words hyphenated");
        for b in at {
            // The word the hyphen splits, and where in it the line ends.
            let start = text[..b].rfind(' ').map_or(0, |i| i + 1);
            let end = text[b..].find([' ', '.']).map_or(text.len(), |i| b + i);
            let word = &text[start..end];
            let point = text[start..b].chars().count();
            assert!(
                hyphen::hyphen_points_for_language(word, &t.para.hyphenation, Some(language)).contains(&point),
                "{language} {composer:?}: {word} broken after {point} letters"
            );
        }
        t.para.hyphenate = false;
        assert_eq!(layout(db(), &t).glyphs.iter().filter(|g| g.len == 0).count(), 0, "{language} {composer:?}: Hyphenate off");
    }
}

/// Justified, hyphenated Greek `text` in a frame as wide as `λέγον-`.
fn narrow_greek(text: &str, composer: Composer) -> TextObject {
    let st = CharStyle { language: Some("el".into()), ..style(14.0) };
    let mut t = area(text, st, Rect::new(0.0, 0.0, natural_width("λέγον-", 14.0) + 1.0, 600.0), Justify::JustifyLeft);
    t.para.composer = composer;
    t.para.hyphenate = true;
    t
}

/// How many characters of `t` come before its first hyphen.
fn first_hyphen(t: &TextObject) -> Option<usize> {
    let at = layout(db(), t).glyphs.iter().find(|g| g.len == 0)?.byte;
    t.plain_text().get(..at).map(|before| before.chars().count())
}

/// `λέγοντες`, whose only mark is an acute, breaks as `λέγον-τες` in a paragraph with a polytonic
/// letter anywhere in its Greek text and as `λέγο-ντες` in any other.
#[test]
fn a_greek_paragraph_breaks_its_words_by_one_spelling() {
    for composer in [Composer::EveryLine, Composer::SingleLine] {
        let polytonic = narrow_greek("λέγοντες ἔχοντες", composer);
        assert_eq!(first_hyphen(&polytonic), Some(5), "{composer:?}: a breathing in the next word");
        assert_eq!(first_hyphen(&narrow_greek("λέγοντες έχοντες", composer)), Some(4), "{composer:?}: monotonic");
        assert_eq!(first_hyphen(&narrow_greek("λέγοντες\nἔχοντες", composer)), Some(4), "{composer:?}: a breathing in the next paragraph");

        let word = "λέγοντες ".len();
        let all = polytonic.plain_text().len();
        // Another size starts another run, which does not change the paragraph's spelling.
        let mut two_runs = polytonic.clone();
        edit::style_range(&mut two_runs.runs, word, all, |s| s.size = 13.0);
        assert_eq!((two_runs.runs.len(), first_hyphen(&two_runs)), (2, Some(5)), "{composer:?}: two runs");
        // A quotation in another language is no Greek text.
        let mut quoted = polytonic.clone();
        edit::style_range(&mut quoted.runs, word, all, |s| s.language = Some("fr".into()));
        assert_eq!(first_hyphen(&quoted), Some(4), "{composer:?}: tagged French");
        // A letter and its breathing in two runs.
        let mut marked = narrow_greek("λέγοντες ε\u{313}χοντες", composer);
        let mark = word + "ε".len();
        edit::style_range(&mut marked.runs, mark, mark + "\u{313}".len(), |s| s.tracking = 1.0);
        assert_eq!((marked.runs.len(), first_hyphen(&marked)), (3, Some(5)), "{composer:?}: the breathing in a run of its own");
        // Latin between two Greek stretches.
        let mut mixed = narrow_greek("λέγοντες (vide) ἔχοντες", composer);
        edit::style_range(&mut mixed.runs, word, word + "(vide) ".len(), |s| s.language = Some("la".into()));
        assert_eq!((mixed.runs.len(), first_hyphen(&mixed)), (3, Some(5)), "{composer:?}: Greek after another language");
    }
}

/// An edit of one word that adds or takes out a paragraph's only polytonic letter changes the breaks
/// of its other words.
#[test]
fn an_edit_changes_the_spelling_of_a_greek_paragraph() {
    let mut t = narrow_greek("λέγοντες έχοντες", Composer::EveryLine);
    assert_eq!(first_hyphen(&t), Some(4));
    let at = "λέγοντες ".len();
    edit::replace_range(&mut t.runs, at, at + "έ".len(), "ἔ");
    assert_eq!((t.plain_text().as_str(), first_hyphen(&t)), ("λέγοντες ἔχοντες", Some(5)));
    edit::replace_range(&mut t.runs, at, at + "ἔ".len(), "έ");
    assert_eq!((t.plain_text().as_str(), first_hyphen(&t)), ("λέγοντες έχοντες", Some(4)));
}

/// A frame of threaded text breaks its first and last paragraphs by the spelling of their parts in
/// other frames, and the paragraphs between by their own.
#[test]
fn a_threaded_frame_takes_the_spelling_of_its_end_paragraphs() {
    let ends = |text: &str, first: bool, last: bool| {
        let mut t = narrow_greek(text, Composer::EveryLine);
        t.polytonic_ends = vectorcraft_doc::PolytonicEnds { first, last };
        first_hyphen(&t)
    };
    assert_eq!(ends("λέγοντες", false, false), Some(4));
    assert_eq!(ends("λέγοντες", true, false), Some(5));
    assert_eq!(ends("λέγοντες", false, true), Some(5));
    // Only the first or the last of two paragraphs has a word that breaks.
    assert_eq!(ends("λέγοντες\nκαι", false, true), Some(4));
    assert_eq!(ends("λέγοντες\nκαι", true, false), Some(5));
    assert_eq!(ends("και\nλέγοντες", true, false), Some(4 + "και\n".chars().count()));
    assert_eq!(ends("και\nλέγοντες", false, true), Some(5 + "και\n".chars().count()));
    assert_eq!(ends("και\nλέγοντες\nκαι", true, true), Some(4 + "και\n".chars().count()));
}

#[test]
fn hyphenated_layout_adds_hyphens() {
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    let mut t = area(text, style(14.0), Rect::new(0.0, 0.0, 120.0, 600.0), Justify::Left);
    let plain = layout(db(), &t);
    t.para.hyphenate = true;
    let hy = layout(db(), &t);
    let hyphens = |l: &TextLayout| l.glyphs.iter().filter(|g| g.len == 0).count();
    assert_eq!(hyphens(&plain), 0);
    assert!(hyphens(&hy) > 0, "some words hyphenated");
    for li in &hy.lines {
        assert!(li.x1 - li.x0 <= 120.0 + 1e-6, "{li:?}");
    }
    // Hyphenation fills lines better: no more lines than without it.
    assert!(hy.lines.len() <= plain.lines.len());
    // The hyphen glyph is the last glyph of its line and has an outline.
    for g in hy.glyphs.iter().filter(|g| g.len == 0) {
        let li = &hy.lines[g.line];
        assert_eq!(li.glyph_end - 1, hy.glyphs.iter().position(|x| std::ptr::eq(x, g)).unwrap());
        assert!(!g.outline.elements().is_empty());
    }
}

/// Preferences › Hyphenation › Exceptions (#394): listing a word stops the layout from breaking it.
#[test]
fn hyphenation_exceptions_keep_listed_words_whole_in_layout() {
    // Same copy as `hyphenated_layout_adds_hyphens` (known to produce soft hyphens at 120pt width).
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    let mut t = area(text, style(14.0), Rect::new(0.0, 0.0, 120.0, 600.0), Justify::Left);
    t.para.hyphenate = true;
    let with_breaks = layout(db(), &t);
    let hyphens = |l: &TextLayout| l.glyphs.iter().filter(|g| g.len == 0).count();
    assert!(hyphens(&with_breaks) > 0, "pattern produces soft hyphens");
    hyphen::with_hyphenation_exceptions_for_test(
        "extraordinarily, comprehensive, typographical, considerations, notwithstanding, everything",
        || {
            let blocked = layout(db(), &t);
            assert_eq!(hyphens(&blocked), 0, "every long word listed: no soft hyphens");
            assert!(blocked.lines.len() >= with_breaks.lines.len());
        },
    );
}

/// The width of the frame [`the_language`] makes: "The lan-" and "language" fit, and "The
/// language" does not.
fn the_language_width() -> f64 {
    natural_width("The lan-", 12.0).max(natural_width("Language", 12.0)) + 1.0
}

/// "The language" (or "The Language") in a frame that holds "The lan-" and not the whole of it,
/// hyphenated.
fn the_language(word: &str, composer: Composer) -> TextObject {
    let text = format!("The {word}");
    let w = the_language_width();
    assert!(w < natural_width(&text, 12.0));
    let mut t = area(&text, style(12.0), Rect::new(0.0, 0.0, w, 400.0), Justify::Left);
    t.para.hyphenate = true;
    t.para.composer = composer;
    t
}

/// Paragraph panel menu › Hyphenation… › Words Longer Than: an 8-letter word that breaks with
/// the default (longer than 5 letters) stays whole when only words longer than 10 letters may
/// break.
#[test]
fn hyphenation_words_longer_than_keeps_shorter_words_whole() {
    let mut t = the_language("language", Composer::SingleLine);
    assert_eq!(line_texts(&t, &layout(db(), &t)), ["The lan", "guage"]);
    t.para.hyphenation.words_longer_than = 10;
    assert_eq!(line_texts(&t, &layout(db(), &t)), ["The", "language"]);
    let mut t = the_language("language", Composer::EveryLine);
    t.para.hyphenation.words_longer_than = 10;
    assert_eq!(line_texts(&t, &layout(db(), &t)), ["The", "language"]);
}

/// Hyphenation… › After First and Before Last: the fewest letters on each side of the hyphen.
#[test]
fn hyphenation_after_first_and_before_last_limit_the_break() {
    let mut t = the_language("language", Composer::SingleLine);
    t.para.hyphenation.after_first = 4;
    assert_eq!(line_texts(&t, &layout(db(), &t)), ["The", "language"]);
    t.para.hyphenation.after_first = 3;
    t.para.hyphenation.before_last = 6;
    assert_eq!(line_texts(&t, &layout(db(), &t)), ["The", "language"]);
}

/// Hyphenation… › Hyphenate Capitalized Words: when it is off, a word that starts with a capital stays whole.
#[test]
fn hyphenation_leaves_capitalized_words_whole_when_off() {
    for composer in [Composer::SingleLine, Composer::EveryLine] {
        let mut t = the_language("Language", composer);
        if composer == Composer::SingleLine {
            assert_eq!(line_texts(&t, &layout(db(), &t)), ["The Lan", "guage"]);
        }
        t.para.hyphenation.capitalized = false;
        assert_eq!(line_texts(&t, &layout(db(), &t)), ["The", "Language"], "{composer:?}");
    }
}

/// Hyphenation… › Hyphenation Zone: with the Single-line Composer, a line whose text before the
/// next word already ends within the zone breaks before that word; the Every-line Composer
/// ignores the zone.
#[test]
fn hyphenation_zone_breaks_before_the_word_with_the_single_line_composer() {
    let mut t = the_language("language", Composer::SingleLine);
    let gap = the_language_width() - natural_width("The", 12.0);
    t.para.hyphenation.zone = gap - 1.0;
    assert_eq!(line_texts(&t, &layout(db(), &t)), ["The lan", "guage"]);
    t.para.hyphenation.zone = gap + 1.0;
    assert_eq!(line_texts(&t, &layout(db(), &t)), ["The", "language"]);
    let mut every = the_language("language", Composer::EveryLine);
    let without = line_texts(&every, &layout(db(), &every));
    every.para.hyphenation.zone = gap + 1.0;
    assert_eq!(line_texts(&every, &layout(db(), &every)), without);
}

/// With the default Hyphenation options, ragged and justified, with either composer: "The
/// language" in a frame that holds "The lan-" breaks as "The lan-" and "guage", only the first
/// line ends with a hyphen. The 6-letter "garden" (longer than the default 5 letters) breaks the
/// same way, as "The gar-" and "den".
#[test]
fn default_hyphenation_options_keep_the_line_breaks() {
    let ends_with_hyphen = |l: &TextLayout| -> Vec<bool> {
        l.lines.iter().map(|li| li.glyph_end > li.glyph_start && l.glyphs.get(li.glyph_end - 1).is_some_and(|g| g.len == 0)).collect()
    };
    for justify in [Justify::Left, Justify::JustifyLeft] {
        for composer in [Composer::SingleLine, Composer::EveryLine] {
            let mut t = the_language("language", composer);
            t.para.justify = justify;
            let l = layout(db(), &t);
            assert_eq!(line_texts(&t, &l), ["The lan", "guage"], "{justify:?} {composer:?}");
            assert_eq!(ends_with_hyphen(&l), [true, false], "{justify:?} {composer:?}");
            let w = natural_width("The gar-", 12.0).max(natural_width("garden", 12.0)) + 1.0;
            assert!(w < natural_width("The garden", 12.0));
            let mut t = area("The garden", style(12.0), Rect::new(0.0, 0.0, w, 400.0), justify);
            t.para.hyphenate = true;
            t.para.composer = composer;
            let l = layout(db(), &t);
            assert_eq!(line_texts(&t, &l), ["The gar", "den"], "{justify:?} {composer:?}");
            assert_eq!(ends_with_hyphen(&l), [true, false], "{justify:?} {composer:?}");
        }
    }
}

/// The longest run of consecutive lines of `l` that end with a hyphen.
fn hyphen_run(l: &TextLayout) -> usize {
    let mut run = 0;
    let mut longest = 0;
    for li in &l.lines {
        let hyphenated = li.glyph_end > li.glyph_start && l.glyphs.get(li.glyph_end - 1).is_some_and(|g| g.len == 0);
        run = if hyphenated { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    longest
}

/// Hyphenation… › Hyphen Limit: at most that many lines in a row end with a hyphen, with either
/// composer; 0 sets no limit.
#[test]
fn hyphen_limit_caps_consecutive_hyphenated_lines() {
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything. ".repeat(3);
    for composer in [Composer::SingleLine, Composer::EveryLine] {
        for justify in [Justify::Left, Justify::JustifyLeft] {
            let mut t = area(text.trim_end(), style(14.0), Rect::new(0.0, 0.0, 120.0, 2000.0), justify);
            t.para.hyphenate = true;
            t.para.composer = composer;
            let free = layout(db(), &t);
            assert!(hyphen_run(&free) >= 2, "{composer:?} {justify:?}: lines in a row end with hyphens without a limit");
            for limit in [1, 2] {
                t.para.hyphenation.hyphen_limit = limit;
                let l = layout(db(), &t);
                assert!(!l.overflow);
                assert!(hyphen_run(&l) >= 1, "{composer:?} {justify:?} {limit}: still hyphenated");
                assert!(hyphen_run(&l) <= limit as usize, "{composer:?} {justify:?} {limit}: {}", hyphen_run(&l));
            }
        }
    }
}

#[test]
fn soft_hyphen_is_invisible_mid_line() {
    let l = layout(db(), &TextObject::point(Point::ZERO, "co\u{00AD}operate", style(20.0)));
    let sh = l.glyphs.iter().find(|g| g.byte == 2).unwrap();
    assert!(sh.outline.elements().is_empty());
    assert_eq!(sh.advance, 0.0);
}

// ---------- area type options ----------

#[test]
fn inset_and_first_baseline_options() {
    let frame = Rect::new(0.0, 0.0, 300.0, 300.0);
    let t = area(COPY, style(12.0), frame, Justify::Left);
    let base = layout(db(), &t);
    let inset = layout_with(db(), &t, &LayoutOptions { inset: 10.0, ..Default::default() });
    for li in &inset.lines {
        assert!(li.x0 >= 10.0 - 1e-6 && li.x1 <= 290.0 + 1e-6);
    }
    assert!((inset.lines[0].baseline - base.lines[0].baseline - 10.0).abs() < 1e-6);
    let lead = layout_with(db(), &t, &LayoutOptions { first_baseline: FirstBaseline::Leading, ..Default::default() });
    assert!((lead.lines[0].baseline - 14.4).abs() < 1e-6, "{}", lead.lines[0].baseline);
    let fixed = layout_with(db(), &t, &LayoutOptions { first_baseline: FirstBaseline::Fixed, first_baseline_min: 30.0, ..Default::default() });
    assert!((fixed.lines[0].baseline - 30.0).abs() < 1e-6);
    let cap = layout_with(db(), &t, &LayoutOptions { first_baseline: FirstBaseline::CapHeight, ..Default::default() });
    assert!(cap.lines[0].baseline < base.lines[0].baseline && cap.lines[0].baseline > 5.0);
}

/// How far below the top of its frame `t`'s first line has its baseline, with `first_baseline`
/// measured by `measure`.
fn first_line_at(db: &FontDb, t: &TextObject, first_baseline: FirstBaseline, measure: FirstBaselineMeasure) -> f64 {
    let mut t = t.clone();
    (t.area.first_baseline, t.area.first_baseline_measure) = (first_baseline, measure);
    layout(db, &t).lines[0].baseline
}

/// How high above its baseline the ink of `letter` reaches, set alone in `st`.
fn ink_top(db: &FontDb, letter: &str, st: CharStyle) -> f64 {
    let l = layout(db, &point(letter, st));
    assert_eq!(l.glyphs.len(), 1, "{letter}");
    -l.glyphs[0].outline.bounding_box().y0
}

/// First Baseline Ascent measured by the letters: the top of the letter d of the first line's font
/// is at the top of the frame, whether or not the line has a d. The letter l and the font's ascent,
/// which are higher in a font whose d is low, don't count. A font without a d has its ascent there,
/// and measured by the font every font has.
#[test]
fn ascent_by_letters_starts_at_the_top_of_the_letter_d() {
    use crate::test_fonts::remapped_source_sans;
    const LOW_D: &str = "Lowdee Sans";
    const NO_D: &str = "Deeless Sans";
    let db = FontDb::with_font_dirs(vec![]);
    let low = remapped_source_sans(LOW_D, "LowdeeSans-Regular", &[('d', 'x'), ('l', 'l'), ('H', 'H')]).unwrap();
    let none = remapped_source_sans(NO_D, "DeelessSans-Regular", &[('l', 'l'), ('H', 'H')]).unwrap();
    assert_eq!((db.add_font(low), db.add_font(none)), (1, 1));
    let styled = |family: &str, v_scale: f64| CharStyle { font_family: family.into(), v_scale, ..style(20.0) };
    let frame = Rect::new(0.0, 0.0, 300.0, 300.0);
    for (family, text, v_scale) in [
        ("Source Sans 3", "dog", 100.0),
        ("Source Sans 3", "HOT", 100.0),
        ("Source Sans 3", "HOT", 150.0),
        ("Source Serif 4", "HOT", 100.0),
        (LOW_D, "dl", 100.0),
        (LOW_D, "Hl", 100.0),
        (NO_D, "Hl", 100.0),
    ] {
        let what = format!("{family}, {text}, {v_scale}%");
        let t = area(text, styled(family, v_scale), frame, Justify::Left);
        let ascent = layout(&db, &t).lines[0].ascent;
        let d = if family == NO_D { ascent } else { ink_top(&db, "d", styled(family, v_scale)) };
        assert!(family == NO_D || d < ascent - 1.0, "{what}: {d} {ascent}");
        let by_letters = first_line_at(&db, &t, FirstBaseline::Ascent, FirstBaselineMeasure::Letters);
        assert!((by_letters - d).abs() < 1e-6, "{what}: {by_letters} for a d {d} high");
        let by_font = first_line_at(&db, &t, FirstBaseline::Ascent, FirstBaselineMeasure::Font);
        assert!((by_font - ascent).abs() < 1e-9, "{what}: {by_font} for an ascent of {ascent}");
    }
    let (d, l) = (ink_top(&db, "d", styled(LOW_D, 100.0)), ink_top(&db, "l", styled(LOW_D, 100.0)));
    assert!(d < l - 1.0, "the d of the font is lower than its l: {d} {l}");
}

/// First Baseline Em Box Height measured by the letters: the middle of the capitals is half an em
/// below the top of the frame. Measured by the font, the top of the frame is 0.88 em above the
/// baseline. A font with an ideograph and vertical metrics has the top of the ideograph's cell there
/// by either measure.
#[test]
fn em_box_height_by_letters_centers_the_em_box_on_the_capitals() {
    use crate::test_fonts::{VERTICAL_TALL, remapped_source_sans, vertical_font, with_tables};
    const IDEOGRAPHIC: &str = "Ideocell Sans";
    let db = FontDb::with_font_dirs(vec![]);
    let frame = Rect::new(0.0, 0.0, 300.0, 300.0);
    let first = |family: &str, measure| {
        let t = area("dog", CharStyle { font_family: family.into(), ..style(20.0) }, frame, Justify::Left);
        first_line_at(&db, &t, FirstBaseline::EmBoxHeight, measure)
    };
    for family in ["Source Serif 4", "Inter", "JetBrains Mono"] {
        let capital = ink_top(&db, "H", CharStyle { font_family: family.into(), ..style(20.0) });
        assert!(capital > 10.0 && capital < 15.0, "{family}: {capital}");
        let by_letters = first(family, FirstBaselineMeasure::Letters);
        assert!((by_letters - capital / 2.0 - 10.0).abs() < 1e-6, "{family}: {by_letters} with capitals {capital} high");
        let by_font = first(family, FirstBaselineMeasure::Font);
        assert!((by_font - 17.6).abs() < 1e-9, "{family}: {by_font}");
    }
    // A cell of 1.4 em whose top is 1.1 em above the baseline: its em box is from -0.1 to 0.9 em.
    let named = remapped_source_sans(IDEOGRAPHIC, "IdeocellSans-Regular", &[('国', VERTICAL_TALL), ('d', 'd'), ('o', 'o'), ('g', 'g')]).unwrap();
    let tables = skrifa::FontRef::new(&named).unwrap();
    let table = |tag: &[u8; 4]| tables.table_data(skrifa::Tag::new(tag)).map(|data| data.as_bytes().to_vec());
    let ideographic = with_tables(&vertical_font(true).unwrap(), &[(b"cmap", table(b"cmap")), (b"name", table(b"name"))]).unwrap();
    assert_eq!(db.add_font(ideographic), 1);
    for measure in [FirstBaselineMeasure::Font, FirstBaselineMeasure::Letters] {
        let at = first(IDEOGRAPHIC, measure);
        assert!((at - 18.0).abs() < 1e-6, "{measure:?}: {at}");
    }
}

/// The first line's own characters decide where it goes by the letters: the highest d of a line of
/// several sizes or fonts, and not that of the line below. A line without characters has the font and
/// the size of its place, and a Min further down sets the baseline.
#[test]
fn the_highest_letter_d_of_the_first_line_decides() {
    let serif = |size: f64| CharStyle { font_family: "Source Serif 4".into(), ..style(size) };
    let d = |st: CharStyle| ink_top(db(), "d", st);
    assert!(d(serif(20.0)) > d(style(20.0)) + 0.1, "the serif's d is higher");
    for (runs, want) in [
        (vec![run("H", 10.0), run("O", 20.0), run("T", 15.0)], d(style(20.0))),
        (vec![run("H", 20.0), TextRun::new("O", serif(20.0))], d(serif(20.0))),
        (vec![run("H\n", 10.0), run("OT", 20.0)], d(style(10.0))),
        (vec![TextRun::new("\n", serif(20.0)), run("HOT", 10.0)], d(serif(20.0))),
    ] {
        let mut t = area("", style(12.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
        t.runs = runs;
        let at = first_line_at(db(), &t, FirstBaseline::Ascent, FirstBaselineMeasure::Letters);
        assert!((at - want).abs() < 1e-6, "{:?}: {at} {want}", t.runs);
        t.area.first_baseline_min = 30.0;
        let at = first_line_at(db(), &t, FirstBaseline::Ascent, FirstBaselineMeasure::Letters);
        assert!((at - 30.0).abs() < 1e-9, "{:?}: {at}", t.runs);
    }
}

/// First Baseline Em Box Height: the top of the first line's ideographic em box (the one leading
/// measured from em box top to top uses) touches the top of the type area inside the inset. On a
/// line of several sizes the largest em box decides, and a Min further down sets the baseline.
#[test]
fn em_box_height_puts_the_first_lines_em_box_top_at_the_type_area_top() {
    let frame = Rect::new(0.0, 0.0, 300.0, 300.0);
    let em_box = |t: &TextObject, inset: f64, min: f64| {
        let opts = LayoutOptions { first_baseline: FirstBaseline::EmBoxHeight, first_baseline_min: min, inset, ..Default::default() };
        layout_with(db(), t, &opts).lines[0].baseline
    };
    // The em box top the EmBoxTop leading model sets a frame's first line at.
    let em_top = |t: &TextObject| {
        let mut t = t.clone();
        t.para.leading_model = vectorcraft_doc::LeadingModel::EmBoxTop;
        layout(db(), &t).lines[0].baseline
    };
    let t = area(COPY, style(12.0), frame, Justify::Left);
    let top = em_top(&t);
    assert!(top > 5.0 && top < 12.0, "{top}");
    let ascent = layout(db(), &t).lines[0].baseline;
    assert!((top - ascent).abs() > 0.1, "not the ascent: {top} {ascent}");
    assert!((em_box(&t, 0.0, 0.0) - top).abs() < 1e-9);
    assert!((em_box(&t, 10.0, 0.0) - (10.0 + top)).abs() < 1e-9, "measured from the inset");
    // A Min nearer the top than the em box changes nothing; one further down is the baseline.
    assert!((em_box(&t, 10.0, top / 2.0) - (10.0 + top)).abs() < 1e-9);
    assert!((em_box(&t, 10.0, 30.0) - 40.0).abs() < 1e-9);
    // 10 pt and 20 pt on the first line: the 20 pt em box top is at the top.
    let mut mixed = area("small Large", style(10.0), frame, Justify::Left);
    mixed.runs = vec![run("small ", 10.0), run("Large", 20.0)];
    let large = area("Large", style(20.0), frame, Justify::Left);
    assert!((em_box(&mixed, 0.0, 0.0) - em_box(&large, 0.0, 0.0)).abs() < 1e-9);
    assert!((em_box(&large, 0.0, 0.0) - 2.0 * top * 10.0 / 12.0).abs() < 1e-6);
}

/// `LineInfo::first_baseline`: each line that starts a column has its baseline that far below the
/// column's top inside the inset, for every first baseline option, with and without a minimum, an
/// inset and lines set higher, in both leading models, and for lines of several sizes (each line in
/// one size).
#[test]
fn lines_starting_a_column_sit_at_their_first_baseline() {
    let paras = [
        ("A heading in large type\n", 24.0),
        ("Body copy in a smaller size that runs over two or three lines of a column.\n", 12.0),
        ("A middle size\n", 18.0),
    ];
    let runs: Vec<TextRun> = paras.repeat(4).into_iter().map(|(text, size)| run(text, size)).collect();
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    let mut other_sizes = 0;
    for model in [vectorcraft_doc::LeadingModel::RomanBaseline, vectorcraft_doc::LeadingModel::EmBoxTop] {
        for first_baseline in [
            FirstBaseline::Ascent,
            FirstBaseline::CapHeight,
            FirstBaseline::XHeight,
            FirstBaseline::Leading,
            FirstBaseline::EmBoxHeight,
            FirstBaseline::Fixed,
        ] {
            for (first_baseline_measure, first_baseline_min, inset, lower) in [
                (FirstBaselineMeasure::Font, 0.0, 0.0, 0.0),
                (FirstBaselineMeasure::Font, 18.0, 6.0, 0.0),
                (FirstBaselineMeasure::Font, 0.0, 6.0, -0.25),
                (FirstBaselineMeasure::Letters, 0.0, 0.0, 0.0),
                (FirstBaselineMeasure::Letters, 0.0, 6.0, -0.25),
            ] {
                for height in [100.0, 120.0, 140.0] {
                    let mut t = area(&text, style(12.0), Rect::new(0.0, 0.0, 420.0, height), Justify::Left);
                    t.runs = runs.clone();
                    t.para.leading_model = model;
                    let opts = LayoutOptions {
                        columns: 3,
                        gutter: 10.0,
                        first_baseline,
                        first_baseline_measure,
                        first_baseline_min,
                        inset,
                        lines_lower: (lower, 0.0),
                        ..Default::default()
                    };
                    let l = layout_with(db(), &t, &opts);
                    let starts: Vec<&LineInfo> =
                        l.lines.iter().enumerate().filter(|(i, li)| *i == 0 || l.lines[i - 1].region != li.region).map(|(_, li)| li).collect();
                    assert_eq!(starts.len(), 3, "{model:?} {first_baseline:?} {height}");
                    other_sizes += starts.iter().filter(|li| li.ascent != starts[0].ascent).count();
                    for li in starts {
                        assert!(
                            (li.baseline - (inset + li.first_baseline)).abs() < 1e-9,
                            "{model:?} {first_baseline:?} {first_baseline_min} {lower} {height}: {li:?}"
                        );
                    }
                }
            }
        }
    }
    assert!(other_sizes >= 20, "lines of another size than the first start {other_sizes} columns");
}

/// `LineInfo::first_baseline` of a line in two sizes, whose first word has the smaller one, that goes
/// on to the next column because the first has no room for that word below its last line.
#[test]
fn a_line_of_two_sizes_starts_the_next_column_at_its_first_baseline() {
    use FirstBaselineMeasure::{Font, Letters};
    let (small, large) = ("One\nTwo\nsmall ", "Large");
    for model in [vectorcraft_doc::LeadingModel::RomanBaseline, vectorcraft_doc::LeadingModel::EmBoxTop] {
        for (first_baseline, first_baseline_measure) in [
            (FirstBaseline::Ascent, Font),
            (FirstBaseline::Ascent, Letters),
            (FirstBaseline::CapHeight, Font),
            (FirstBaseline::XHeight, Font),
            (FirstBaseline::Leading, Font),
            (FirstBaseline::EmBoxHeight, Font),
            (FirstBaseline::EmBoxHeight, Letters),
        ] {
            for lower in [0.0, 0.25] {
                let what = format!("{model:?} {first_baseline:?} {first_baseline_measure:?} {lower}");
                // Two lines of 12 pt fit in a column, and a third one doesn't.
                let mut t = area("", style(12.0), Rect::new(0.0, 0.0, 420.0, 36.5), Justify::Left);
                t.runs = vec![run(small, 12.0), run(large, 18.0)];
                t.para.leading_model = model;
                let lines_lower = (lower, 0.0);
                let opts = LayoutOptions { columns: 2, gutter: 20.0, first_baseline, first_baseline_measure, lines_lower, ..Default::default() };
                let l = layout_with(db(), &t, &opts);
                let regions: Vec<usize> = l.lines.iter().map(|li| li.region).collect();
                assert_eq!(regions, [0, 0, 1], "{what}");
                let line = &l.lines[2];
                assert!(line.ascent > 1.4 * l.lines[0].ascent, "{what}: {line:?}");
                assert!((line.baseline - line.first_baseline).abs() < 1e-9, "{what}: {line:?}");
            }
        }
    }
}

/// `LayoutOptions::lines_lower`: the lines go lower by a share of the first line's ascent, twice as
/// far at twice the size, and their glyphs with them. With Justify the first and the last line have a
/// share each, and the line halfway between them goes half of both.
#[test]
fn lines_go_lower_by_shares_of_the_first_line_s_ascent() {
    use vectorcraft_doc::VerticalAlign::{Bottom, Center, Justify as Spread, Top};
    let round = craft_geom::shapes::ellipse(Rect::new(0.0, 0.0, 300.0, 300.0));
    let rect = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 300.0, 300.0));
    for (align, frame, vertical, want) in [
        (Top, &rect, false, [0.25, 0.25, 0.25]),
        (Center, &rect, false, [0.25, 0.25, 0.25]),
        (Bottom, &rect, false, [0.25, 0.25, 0.25]),
        (Spread, &rect, false, [0.25, -0.125, -0.5]),
        (Center, &round, false, [0.25, 0.25, 0.25]),
        (Top, &rect, true, [0.25, 0.25, 0.25]),
        (Center, &rect, true, [0.25, 0.25, 0.25]),
        (Spread, &rect, true, [0.25, -0.125, -0.5]),
    ] {
        for size in [12.0, 24.0] {
            let what = format!("{align:?}, vertical {vertical}, {size} pt");
            let mut t = area("One\nTwo\nSix", style(size), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
            (t.kind, t.vertical) = (TextKind::Area { frame: frame.clone() }, vertical);
            if align == Spread {
                // Both shares use the first line's ascent, even when the last line is larger.
                edit::style_range(&mut t.runs, "One\nTwo\n".len(), "One\nTwo\nSix".len(), |s| s.size *= 2.0);
            }
            let at = |lines_lower| layout_with(db(), &t, &LayoutOptions { vertical_align: align, lines_lower, ..Default::default() });
            let (plain, lower) = (at((0.0, 0.0)), at((0.25, -0.5)));
            assert_eq!((plain.lines.len(), lower.lines.len()), (3, 3), "{what}");
            let ascent = plain.lines[0].ascent;
            assert!(ascent > size / 4.0, "{what}: {ascent}");
            if align == Spread {
                assert!(plain.lines[2].ascent > ascent, "{what}");
            }
            for ((before, after), share) in plain.lines.iter().zip(&lower.lines).zip(want) {
                let by = after.baseline - before.baseline;
                assert!((by - share * ascent).abs() < 1e-6, "{what}: {by} for {share} of {ascent}");
            }
            let centers = |l: &TextLayout| -> Vec<(usize, Point)> {
                let drawn = l.glyphs.iter().filter(|g| !g.outline.elements().is_empty());
                drawn.map(|g| (g.line, g.outline.bounding_box().center())).collect()
            };
            let (before, after) = (centers(&plain), centers(&lower));
            assert_eq!((before.len(), after.len()), (9, 9), "{what}");
            for ((line, from), (_, to)) in before.into_iter().zip(after) {
                let by = lower.lines[line].baseline - plain.lines[line].baseline;
                // A vertical line's height is how far left of the frame's right edge it is.
                let down = if vertical { from.x - to.x } else { to.y - from.y };
                assert!((down - by).abs() < 1e-6, "{what}: a glyph goes {down}, its line {by}");
            }
        }
    }
    // A first baseline that its minimum sets stays there.
    let t = area("One", style(12.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
    for vertical_align in [Top, Spread] {
        for first_baseline in [FirstBaseline::Fixed, FirstBaseline::Ascent] {
            let opts = LayoutOptions { first_baseline, first_baseline_min: 40.0, vertical_align, lines_lower: (0.25, 0.0), ..Default::default() };
            let at = layout_with(db(), &t, &opts).lines[0].baseline;
            assert!((at - 40.0).abs() < 1e-9, "{vertical_align:?}, {first_baseline:?}: {at}");
        }
    }
}

/// Top and Justify put the first line at the same height: lower by its share, no higher than the First
/// Baseline minimum, and at that minimum when the line is above it without the share.
#[test]
fn top_and_justify_put_the_first_line_at_the_same_height() {
    let mut t = area("One\nTwo", style(12.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
    let ascent = layout(db(), &t).lines[0].ascent;
    // The share, the minimum and the first baseline, each in ascents.
    for (first, min, want) in [(0.25, 0.0, 1.25), (0.25, 1.125, 1.125), (-0.25, 0.0, 0.75), (-0.25, 0.875, 0.875)] {
        t.area.first_baseline_min = min * ascent;
        t.area.line_shift = Some(vectorcraft_doc::LineShift { first, ..Default::default() });
        for align in [VerticalAlign::Top, VerticalAlign::Justify] {
            t.area.vertical_align = align;
            let at = layout(db(), &t).lines[0].baseline;
            assert!((at - want * ascent).abs() < 1e-9, "{align:?}, {first} lower, at least {min}: {at}");
        }
    }
}

/// Aligned lines that just fit their frame are all there when they go lower
/// (`LayoutOptions::lines_lower`). Justified ones are between the places of the first and the last, and
/// at least their leading apart.
#[test]
fn lines_that_just_fit_are_all_there_when_they_go_lower() {
    let text = "One\nTwo\nSix";
    let free = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left)).lines;
    let (ascent, height) = (free[0].ascent, free[2].baseline + free[2].descent);
    let t = area(text, style(12.0), Rect::new(0.0, 0.0, 300.0, height), Justify::Left);
    for (align, last, shares) in [
        (VerticalAlign::Center, -0.5, [0.25, 0.25, 0.25]),
        (VerticalAlign::Bottom, -0.5, [0.25, 0.25, 0.25]),
        (VerticalAlign::Justify, -0.5, [0.25, 0.25, 0.25]),
        (VerticalAlign::Justify, 0.5, [0.25, 0.375, 0.5]),
    ] {
        let lower = layout_with(db(), &t, &LayoutOptions { lines_lower: (0.25, last), ..valign(align) });
        assert_eq!((lower.lines.len(), lower.overflow), (3, false), "{align:?}");
        for ((before, after), share) in free.iter().zip(&lower.lines).zip(shares) {
            let by = after.baseline - before.baseline;
            assert!((by - share * ascent).abs() < 1e-6, "{align:?}: {by} for {share} of {ascent}");
        }
    }
}

/// Justified lines whose shares would take more space than a shortened frame has between them stay at
/// least their leading apart, beside an object that text wraps around too.
#[test]
fn justified_lines_keep_their_leading_when_the_frame_is_shortened() {
    let mut t = area("One\nTwo", style(12.0), Rect::new(0.0, 0.0, 300.0, 150.0), Justify::Left);
    let top = layout(db(), &t);
    assert_eq!(top.lines.len(), 2);
    let (first, last) = (&top.lines[0], &top.lines[1]);
    let leading = last.baseline - first.baseline;
    let height = last.baseline + last.descent + 0.25 * first.ascent;
    let frame = craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 300.0, height));
    t.area.vertical_align = VerticalAlign::Justify;
    t.area.line_shift = Some(vectorcraft_doc::LineShift { vertical_align: VerticalAlign::Justify, first: 0.5, last: -0.5, ..Default::default() });
    let tall = layout(db(), &t);
    assert!(tall.lines[1].baseline - tall.lines[0].baseline > leading);
    t.reframe(frame);

    let obstacle = craft_geom::shapes::rectangle(Rect::new(240.0, -20.0, 320.0, height + 20.0));
    for wrap in [false, true] {
        if wrap {
            t.wrap.push(vectorcraft_doc::WrapShape { member_ends: vec![], path: obstacle.clone(), wrap: Default::default() });
        }
        let short = layout(db(), &t);
        assert_eq!((short.lines.len(), short.overflow), (2, false), "wrap {wrap}");
        assert!(short.lines[0].baseline > first.baseline + 0.25 * first.ascent, "wrap {wrap}");
        let gap = short.lines[1].baseline - short.lines[0].baseline;
        assert!(gap >= leading - 1e-6, "wrap {wrap}: {gap} is less than {leading}");
    }
}

#[test]
fn rows_and_columns_flow_in_order() {
    let text = COPY.repeat(2);
    let t = area(&text, style(12.0), Rect::new(0.0, 0.0, 400.0, 300.0), Justify::Left);
    let l = layout_with(db(), &t, &LayoutOptions { rows: 2, columns: 2, gutter: 10.0, ..Default::default() });
    assert_eq!(l.frames.len(), 4);
    // Text order: column 1 (top then bottom cell), then column 2.
    let first_col2 = l.lines.iter().position(|li| li.x0 > 200.0).expect("reaches column 2");
    assert!(l.lines[..first_col2].iter().any(|li| li.baseline > 155.0), "fills the lower cell of column 1 first");
    for w in l.lines.windows(2) {
        assert!(w[1].start >= w[0].start);
    }
}

/// Layout clamps area type's rows and columns to 100 each: 2^60 rows or columns with 100 of the
/// other, 2^32 of each, and `usize::MAX` of each lay out as 100 rows and 100 columns.
#[test]
fn area_type_lays_out_in_at_most_100_rows_and_100_columns() {
    // At 100 by 100, a cell is about 98 by 28 pt.
    let with = |rows: usize, columns: usize| {
        let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 10_000.0, 3_000.0), Justify::Left);
        t.area.rows = rows;
        t.area.columns = columns;
        t.area.gutter = 2.0;
        layout_soon(&t)
    };
    let most = with(100, 100);
    assert_eq!(most.frames.len(), 10_000);
    assert!(!most.overflow && most.lines.len() > 10, "{:?}", line_places(&most));
    for (rows, columns) in [(1 << 60, 100), (100, 1 << 60), (1 << 32, 1 << 32), (usize::MAX, usize::MAX)] {
        let l = with(rows, columns);
        assert_eq!((&l.frames, line_places(&l)), (&most.frames, line_places(&most)), "{rows} by {columns}");
    }
}

// ---------- vertical alignment ----------

fn valign(a: VerticalAlign) -> LayoutOptions {
    LayoutOptions { vertical_align: a, ..Default::default() }
}

/// (space above the first line's ascent, space below the last line's descent) in `0..h`.
fn block_space(l: &TextLayout, h: f64) -> (f64, f64) {
    let (first, last) = (l.lines.first().unwrap(), l.lines.last().unwrap());
    (first.baseline - first.ascent, h - (last.baseline + last.descent))
}

#[test]
fn vertical_align_center_bottom_and_justify_in_a_rectangle() {
    let t = area("First line\nSecond line\nThird line", style(12.0), Rect::new(0.0, 0.0, 200.0, 300.0), Justify::Left);
    let top = layout(db(), &t);
    let (above, below) = block_space(&top, 300.0);
    assert!(above.abs() < 1e-6 && below > 200.0);
    let center = layout_with(db(), &t, &valign(VerticalAlign::Center));
    let (a, b) = block_space(&center, 300.0);
    assert!((a - b).abs() < 1e-6 && a > 100.0, "{a} {b}");
    // The model field reaches layout().
    let mut tc = t.clone();
    tc.area.vertical_align = VerticalAlign::Center;
    assert!((layout(db(), &tc).lines[0].baseline - center.lines[0].baseline).abs() < 1e-9);
    // Lines, glyph origins, outlines and transforms move together.
    let d = center.lines[0].baseline - top.lines[0].baseline;
    for (g, h) in center.glyphs.iter().zip(&top.glyphs) {
        assert!((g.origin.y - h.origin.y - d).abs() < 1e-9);
        assert!((g.xf.translation().y - h.xf.translation().y - d).abs() < 1e-9);
        if !h.outline.elements().is_empty() {
            assert!((g.outline.bounding_box().y0 - h.outline.bounding_box().y0 - d).abs() < 1e-6);
        }
    }
    assert!(center.bounds.y0 > top.bounds.y0 + 100.0);
    let bottom = layout_with(db(), &t, &valign(VerticalAlign::Bottom));
    let (a, b) = block_space(&bottom, 300.0);
    assert!(b.abs() < 1e-6 && a > 200.0);
    // Justify: the first line stays, the last one reaches the bottom, gaps are equal.
    let just = layout_with(db(), &t, &valign(VerticalAlign::Justify));
    let (a, b) = block_space(&just, 300.0);
    assert!(a.abs() < 1e-6 && b.abs() < 1e-6, "{a} {b}");
    let gaps: Vec<f64> = just.lines.windows(2).map(|w| w[1].baseline - w[0].baseline).collect();
    assert!(gaps.len() == 2 && (gaps[0] - gaps[1]).abs() < 1e-6 && gaps[0] > 100.0);
    // A single line justifies to the top.
    let one = area("Alone", style(12.0), Rect::new(0.0, 0.0, 200.0, 300.0), Justify::Left);
    assert_eq!(layout_with(db(), &one, &valign(VerticalAlign::Justify)).lines[0].baseline, layout(db(), &one).lines[0].baseline);
    // Inset: the space is measured inside it.
    let inset = layout_with(db(), &t, &LayoutOptions { inset: 10.0, vertical_align: VerticalAlign::Bottom, ..Default::default() });
    assert!(block_space(&inset, 290.0).1.abs() < 1e-6);
}

#[test]
fn vertical_align_leaves_overflowing_text_where_it_is() {
    let text = COPY.repeat(4);
    let t = area(&text, style(12.0), Rect::new(0.0, 0.0, 200.0, 100.0), Justify::Left);
    let top = layout(db(), &t);
    assert!(top.overflow);
    for a in [VerticalAlign::Center, VerticalAlign::Bottom, VerticalAlign::Justify] {
        let l = layout_with(db(), &t, &valign(a));
        assert!(l.overflow);
        assert_eq!(l.lines.len(), top.lines.len());
        assert_eq!(l.lines.last().unwrap().end, top.lines.last().unwrap().end);
        // A full cell has less than a line of space left: the lines barely move.
        assert!(l.lines[0].baseline - top.lines[0].baseline < top.lines[0].ascent + top.lines[0].descent);
        assert!(block_space(&l, 100.0).1 >= -1e-6);
    }
}

#[test]
fn vertical_align_acts_on_each_column_on_its_own() {
    // Enough text for column 1 and a few lines of column 2.
    let t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 420.0, 120.0), Justify::Left);
    let opts = |a| LayoutOptions { columns: 2, gutter: 20.0, vertical_align: a, ..Default::default() };
    let top = layout_with(db(), &t, &opts(VerticalAlign::Top));
    let col = |l: &TextLayout, c: usize| l.lines.iter().filter(|li| li.region == c).cloned().collect::<Vec<_>>();
    assert!(!top.overflow && !col(&top, 0).is_empty() && !col(&top, 1).is_empty());
    assert!(col(&top, 1).iter().all(|li| li.x0 >= 220.0 - 1e-6));
    let bottom = layout_with(db(), &t, &opts(VerticalAlign::Bottom));
    for c in 0..2 {
        let last = col(&bottom, c).last().cloned().unwrap();
        assert!((last.baseline + last.descent - 120.0).abs() < 1e-6, "column {c} ends at the bottom");
    }
    let shift = |c: usize| col(&bottom, c)[0].baseline - col(&top, c)[0].baseline;
    assert!(shift(1) > shift(0) + 20.0, "the short column moves further: {} {}", shift(0), shift(1));
}

#[test]
fn vertical_align_in_a_circle_reflows_and_stays_inside() {
    let circle = Circle::new((150.0, 150.0), 120.0).to_path(0.1);
    let t = area_path("Centred text in a round frame flows again at its new height.", style(12.0), &circle, Justify::Left);
    let top = layout(db(), &t);
    for a in [VerticalAlign::Center, VerticalAlign::Bottom, VerticalAlign::Justify] {
        let l = layout_with(db(), &t, &valign(a));
        assert!(!l.overflow, "{a:?}");
        assert_eq!(l.lines.last().unwrap().end, top.lines.last().unwrap().end);
        let moved = if a == VerticalAlign::Justify {
            l.lines.last().unwrap().baseline - top.lines.last().unwrap().baseline
        } else {
            l.lines[0].baseline - top.lines[0].baseline
        };
        assert!(moved > 20.0, "{a:?} {moved}");
        for g in l.glyphs.iter().filter(|g| !g.outline.elements().is_empty()) {
            let b = g.outline.bounding_box();
            for p in [Point::new(b.x0, b.y0), Point::new(b.x1, b.y1)] {
                assert!((p - Point::new(150.0, 150.0)).hypot() <= 121.0, "{a:?} {p:?}");
            }
        }
    }
    let c = layout_with(db(), &t, &valign(VerticalAlign::Center));
    let (above, below) = block_space(&c, 270.0);
    assert!((above - 30.0 - below).abs() < 10.0, "roughly centred: {above} {below}");
}

#[test]
fn vertical_align_with_text_wrap_flows_again_around_the_object() {
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 300.0, 400.0), Justify::Left);
    let obstacle = Rect::new(100.0, 250.0, 200.0, 330.0).to_path(0.1);
    t.wrap = vec![vectorcraft_doc::WrapShape { member_ends: Vec::new(), path: PathData::from_bezpath(&obstacle), wrap: Default::default() }];
    let top = layout(db(), &t);
    let bottom = layout_with(db(), &t, &valign(VerticalAlign::Bottom));
    assert!(!bottom.overflow);
    assert_eq!(bottom.lines.last().unwrap().end, top.lines.last().unwrap().end);
    let last = bottom.lines.last().unwrap();
    assert!(400.0 - (last.baseline + last.descent) < 15.0, "near the bottom: {}", last.baseline);
    // Lines beside the object leave room for it (offset 6 pt).
    for li in bottom.lines.iter().filter(|li| li.baseline + li.descent > 244.0 && li.baseline - li.ascent < 336.0) {
        assert!(li.x1 <= 94.0 + 1e-6 || li.x0 >= 206.0 - 1e-6, "{li:?}");
    }
}

/// Lines that go lower than Center puts them (`LayoutOptions::lines_lower`) are set again for the width
/// that a round frame has there, and clear of an object that text wraps around. When they have no room
/// there they stay centered.
#[test]
fn lines_that_go_lower_keep_inside_a_round_frame_and_clear_of_an_object() {
    let center = |t: &TextObject, lines_lower| layout_with(db(), t, &LayoutOptions { lines_lower, ..valign(VerticalAlign::Center) });
    let both = |t: &TextObject| (center(t, (0.0, 0.0)), center(t, (1.0, 0.0)));
    let round = area_path(COPY, style(12.0), &Circle::new((150.0, 150.0), 120.0).to_path(0.1), Justify::Left);
    let (plain, lower) = both(&round);
    assert_eq!((lower.overflow, lower.lines.last().unwrap().end), (false, plain.lines.last().unwrap().end));
    let by = lower.lines[0].baseline - plain.lines[0].baseline;
    assert!((by - plain.lines[0].ascent).abs() < 1e-6, "{by}");
    for g in lower.glyphs.iter().filter(|g| !g.outline.elements().is_empty()) {
        let b = g.outline.bounding_box();
        for p in [Point::new(b.x0, b.y0), Point::new(b.x1, b.y0), Point::new(b.x0, b.y1), Point::new(b.x1, b.y1)] {
            assert!((p - Point::new(150.0, 150.0)).hypot() <= 121.0, "{p:?}");
        }
    }

    // An object 2 pt below the centered lines, past the 6 pt that keep text from it.
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 300.0, 400.0), Justify::Left);
    let last = center(&t, (0.0, 0.0)).lines.pop().unwrap();
    let top = last.baseline + last.descent + 8.0;
    let around = |x0: f64, x1: f64, y1: f64| {
        let path = PathData::from_bezpath(&Rect::new(x0, top, x1, y1).to_path(0.1));
        vec![vectorcraft_doc::WrapShape { member_ends: Vec::new(), path, wrap: Default::default() }]
    };
    t.wrap = around(100.0, 200.0, top + 60.0);
    let (plain, lower) = both(&t);
    assert_eq!((lower.overflow, lower.lines.last().unwrap().end), (false, plain.lines.last().unwrap().end));
    let by = lower.lines[0].baseline - plain.lines[0].baseline;
    assert!((by - plain.lines[0].ascent).abs() < 1e-6, "{by}");
    let beside: Vec<_> = lower.lines.iter().filter(|l| l.baseline + l.descent > top - 6.0 && l.baseline - l.ascent < top + 66.0).collect();
    assert!(!beside.is_empty(), "a line reaches the object");
    for l in beside {
        assert!(l.x1 <= 94.0 + 1e-6 || l.x0 >= 206.0 - 1e-6, "{l:?}");
    }

    // An object as wide as the frame, down to its bottom, leaves no room.
    t.wrap = around(-10.0, 310.0, 410.0);
    let (plain, lower) = both(&t);
    let baselines = |l: &TextLayout| l.lines.iter().map(|l| l.baseline).collect::<Vec<_>>();
    assert!(plain.lines.len() > 2, "{}", plain.lines.len());
    assert_eq!(baselines(&lower), baselines(&plain));
}

/// With Justify, the two parts of a line on both sides of an object go lower by as much, and count once
/// on the way to the last line (`LayoutOptions::lines_lower`).
#[test]
fn both_parts_of_a_justified_line_around_an_object_go_as_low() {
    let mut t = area(COPY, style(12.0), Rect::new(0.0, 0.0, 300.0, 400.0), Justify::Left);
    let object = Rect::new(120.0, -20.0, 180.0, 420.0).to_path(0.1);
    t.wrap = vec![vectorcraft_doc::WrapShape { member_ends: Vec::new(), path: PathData::from_bezpath(&object), wrap: Default::default() }];
    let at = |last| layout_with(db(), &t, &LayoutOptions { lines_lower: (0.0, last), ..valign(VerticalAlign::Justify) });
    let (plain, lower) = (at(0.0), at(-0.5));
    let mut baselines: Vec<f64> = plain.lines.iter().map(|l| l.baseline).collect();
    baselines.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    assert!(baselines.len() > 2 && baselines.len() < plain.lines.len(), "{} of {}", baselines.len(), plain.lines.len());
    assert_eq!(lower.lines.len(), plain.lines.len());
    let last = -0.5 * plain.lines[0].ascent;
    for (before, after) in plain.lines.iter().zip(&lower.lines) {
        let step = baselines.iter().position(|b| (b - before.baseline).abs() < 1e-6).unwrap();
        let want = last * step as f64 / (baselines.len() - 1) as f64;
        assert!((after.baseline - before.baseline - want).abs() < 1e-6, "{step}: {} to {}", before.baseline, after.baseline);
    }
}

/// A centered line is at the same height in a round frame as in a rectangle, whichever way its first
/// baseline is measured.
#[test]
fn a_centered_line_is_as_high_in_a_round_frame_as_in_a_rectangle() {
    let round = Circle::new((150.0, 150.0), 150.0).to_path(0.01);
    let rect = Rect::new(0.0, 0.0, 300.0, 300.0).to_path(0.1);
    let centered = |frame: &kurbo::BezPath, measure: FirstBaselineMeasure| {
        let mut t = area_path("One", style(40.0), frame, Justify::Left);
        (t.area.vertical_align, t.area.first_baseline_measure) = (VerticalAlign::Center, measure);
        layout(db(), &t).lines[0].baseline
    };
    for measure in [FirstBaselineMeasure::Font, FirstBaselineMeasure::Letters] {
        let (round, rect) = (centered(&round, measure), centered(&rect, measure));
        assert!((round - rect).abs() < 0.3, "{measure:?}: {round} in the circle, {rect} in the rectangle");
    }
    let [font, letters] = [FirstBaselineMeasure::Font, FirstBaselineMeasure::Letters].map(|measure| centered(&rect, measure));
    assert!(letters < font - 1.0, "the measures differ: {letters} {font}");
}

#[test]
fn vertical_align_on_vertical_type_moves_columns_along_the_block_axis() {
    // Vertical type: the block axis runs right to left, so "bottom" is the frame's left edge.
    let mut t = area("Tate\nYoko", style(20.0), Rect::new(0.0, 0.0, 200.0, 100.0), Justify::Left);
    t.vertical = true;
    let top = layout(db(), &t);
    let bottom = layout_with(db(), &t, &valign(VerticalAlign::Bottom));
    let center = layout_with(db(), &t, &valign(VerticalAlign::Center));
    assert!(top.bounds.x1 > 190.0 && top.bounds.x0 > 100.0, "{:?}", top.bounds);
    assert!(bottom.bounds.x0.abs() < 0.5, "{:?}", bottom.bounds);
    assert!((center.bounds.x0 - (200.0 - center.bounds.x1)).abs() < 0.5, "{:?}", center.bounds);
    // Glyphs stay inside the frame; lines keep line-space coordinates.
    for g in &bottom.glyphs {
        assert!(g.origin.x >= -1e-6 && g.origin.x <= 200.0 + 1e-6);
    }
}

/// Top-to-Top leading (em box top to em box top): the first line hangs from the frame's top and a
/// line's leading is the space below it. Vertical alignment measures the space from the lines that
/// model placed, keeps their spacing when it shifts them, and justify adds its share on top of it.
#[test]
fn vertical_align_with_top_to_top_leading() {
    use vectorcraft_doc::LeadingModel;
    let st = |size: f64| CharStyle { size, leading: Some(size * 1.5), ..style(size) };
    let mut t = area("", st(40.0), Rect::new(0.0, 0.0, 200.0, 300.0), Justify::Left);
    t.runs = vec![TextRun { text: "大\n".into(), style: st(40.0), inline: None }, TextRun { text: "小\n中".into(), style: st(20.0), inline: None }];
    t.para.leading_model = LeadingModel::EmBoxTop;
    let top = layout(db(), &t);
    assert_eq!(top.lines.len(), 3);
    // The em box top sits 0.88 em above the baseline in the craft-fonts CJK faces; a system
    // fallback (no craft-fonts) has its own metrics, which the relative checks below don't need.
    if !crate::CRAFT_FONTS.is_empty() {
        assert!((top.lines[0].baseline - 0.88 * 40.0).abs() < 0.01, "first em box at the top: {}", top.lines[0].baseline);
    }
    let gaps = |l: &TextLayout| l.lines.windows(2).map(|w| w[1].baseline - w[0].baseline).collect::<Vec<_>>();
    let bottom = layout_with(db(), &t, &valign(VerticalAlign::Bottom));
    assert!(block_space(&bottom, 300.0).1.abs() < 1e-6, "{:?}", block_space(&bottom, 300.0));
    for (a, b) in gaps(&bottom).iter().zip(gaps(&top)) {
        assert!((a - b).abs() < 1e-6, "spacing kept: {a} {b}");
    }
    let center = layout_with(db(), &t, &valign(VerticalAlign::Center));
    let d = center.lines[0].baseline - top.lines[0].baseline;
    assert!((d - block_space(&top, 300.0).1 * 0.5).abs() < 1e-6, "{d}");
    let just = layout_with(db(), &t, &valign(VerticalAlign::Justify));
    assert!((just.lines[0].baseline - top.lines[0].baseline).abs() < 1e-9, "the first line stays");
    assert!(block_space(&just, 300.0).1.abs() < 1e-6);
    let extra: Vec<f64> = gaps(&just).iter().zip(gaps(&top)).map(|(a, b)| a - b).collect();
    assert!(extra.len() == 2 && (extra[0] - extra[1]).abs() < 1e-6 && extra[0] > 50.0, "{extra:?}");
    // A round frame reflows with Top-to-Top leading too, without losing text.
    let circle = Circle::new((150.0, 150.0), 120.0).to_path(0.1);
    let mut round = area_path("", st(20.0), &circle, Justify::Left);
    round.runs = t.runs.clone();
    round.para.leading_model = LeadingModel::EmBoxTop;
    let rtop = layout(db(), &round);
    for a in [VerticalAlign::Center, VerticalAlign::Bottom, VerticalAlign::Justify] {
        let l = layout_with(db(), &round, &valign(a));
        assert!(!l.overflow, "{a:?}");
        assert_eq!(l.lines.last().unwrap().end, rtop.lines.last().unwrap().end);
        // The 40 pt line starts low in the circle already, so centring moves it a little.
        let want = if a == VerticalAlign::Center { 1.0 } else { 20.0 };
        assert!(l.lines.last().unwrap().baseline > rtop.lines.last().unwrap().baseline + want, "{a:?}");
    }
}

// ---------- OpenType ----------

#[test]
fn opentype_ligature_switches() {
    let serif = CharStyle { font_family: "Source Serif 4".into(), ..style(20.0) };
    let t = TextObject::point(Point::ZERO, "fi", serif.clone());
    assert_eq!(layout(db(), &t).glyphs.len(), 1, "fi ligature by default");
    let off = LayoutOptions { features: OtFeatures { ligatures: false, ..Default::default() }, ..Default::default() };
    assert_eq!(layout_with(db(), &t, &off).glyphs.len(), 2);
    let fi = |tracking: f64, features: &[&str]| {
        let st = CharStyle { tracking, features: features.iter().map(|s| s.to_string()).collect(), ..serif.clone() };
        layout(db(), &TextObject::point(Point::ZERO, "fi", st)).glyphs.len()
    };
    // Small tracking adjustments (fitting a line) keep the ligature.
    assert_eq!(fi(-5.0, &[]), 1, "tracking -5 keeps fi");
    assert_eq!(fi(20.0, &[]), 1, "tracking +20 keeps fi");
    let (tight, loose) = LIGATURE_TRACKING_LIMITS;
    assert_eq!((fi(tight, &[]), fi(loose, &[])), (1, 1), "the limits themselves keep fi");
    // Real letterspacing suppresses ligatures (as letterspaced type should), condensing sooner...
    assert_eq!(fi(100.0, &[]), 2, "tracking 100 drops fi");
    assert_eq!(fi(-30.0, &[]), 2, "tracking -30 drops fi");
    assert_eq!(fi(-100.0, &[]), 2, "tracking -100 drops fi");
    // ...unless the character turns them on explicitly.
    assert_eq!(fi(100.0, &["liga"]), 1, "explicit liga wins over tracking");
    assert_eq!(fi(100.0, &["+liga"]), 1);
    assert_eq!(fi(100.0, &["liga", "-liga"]), 2, "the last tag wins");
    assert_eq!(fi(0.0, &["-liga"]), 2, "explicit off still turns it off");
    let f = OtFeatures::from_tags(["dlig", "-liga", "smcp", "onum", "bogus"]);
    assert!(f.discretionary_ligatures && !f.ligatures && f.small_caps && f.oldstyle_figures && !f.fractions);
}

#[test]
fn face_charmap_for_glyphs_panel() {
    let f = db().face("Source Sans 3", "Regular").unwrap();
    let chars = f.chars();
    assert!(chars.len() > 200, "{}", chars.len());
    assert!(chars.windows(2).all(|w| w[0].0 < w[1].0));
    let a = f.glyph_for('A');
    assert!(a != 0 && chars.iter().any(|&(c, g)| c == 'A' && g == a));
    assert!(f.advance(a) > 0.0);
    assert!(!db().outline(&f, a).elements().is_empty());
    assert_eq!(f.units_per_em(), 1000.0);
}

#[test]
fn uncovered_characters_do_not_break_layout() {
    // Private-use code point: no font covers it (system fallback is tried at most once and
    // remembered); layout still places a .notdef-width glyph.
    let l = layout(db(), &TextObject::point(Point::ZERO, "a\u{F8FF}\u{E000}b", style(12.0)));
    assert_eq!(l.lines.len(), 1);
    assert!(l.glyphs.len() >= 3);
}

// ---------- kerning across style runs ----------

/// 40 pt "AVAV" in Source Sans 3, which kerns A and V, with the character at `byte` restyled by
/// `restyle`.
fn avav(byte: usize, restyle: impl FnMut(&mut CharStyle)) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, "AVAV", style(40.0));
    edit::style_range(&mut t.runs, byte, byte + 1, restyle);
    t
}

/// Each glyph's source byte, pen position along the line and advance.
fn pens(t: &TextObject) -> Vec<(usize, f64, f64)> {
    layout(db(), t).glyphs.iter().map(|g| (g.byte, g.origin.x, g.advance)).collect()
}

#[test]
fn restyling_one_character_keeps_its_kerning_with_its_neighbors() {
    let plain = pens(&TextObject::point(Point::ZERO, "AVAV", style(40.0)));
    let unkerned = pens(&TextObject::point(Point::ZERO, "AVAV", CharStyle { kerning: Some(0.0), ..style(40.0) }));
    assert!((plain[0].2 - unkerned[0].2).abs() > 0.1, "the font kerns A and V: {plain:?} {unkerned:?}");
    type Restyle = fn(&mut CharStyle);
    let restyles: [(&str, Restyle); _] = [
        ("fill", |s| s.fill = Default::default()),
        ("stroke", |s| {
            s.stroke = s.fill.clone();
            s.stroke_width = 2.0;
        }),
        ("underline", |s| s.underline = true),
        ("strikethrough", |s| s.strikethrough = true),
        ("overprint", |s| s.overprint_fill = true),
        ("character style", |s| s.style_name = Some("Accent".into())),
        ("leading", |s| s.leading = Some(60.0)),
        ("baseline shift", |s| s.baseline_shift = 5.0),
        ("character alignment", |s| s.char_align = vectorcraft_doc::CharAlign::EmBoxCenter),
    ];
    for byte in 0..4 {
        for (what, restyle) in restyles {
            let t = avav(byte, restyle);
            assert_eq!(t.runs.len(), if byte == 0 || byte == 3 { 2 } else { 3 }, "{what} on byte {byte}");
            assert_eq!(pens(&t), plain, "{what} on byte {byte} moves no glyph");
            let l = layout(db(), &t);
            for g in &l.glyphs {
                assert_eq!(g.run, usize::from(byte > 0 && g.byte >= byte) + usize::from(g.byte > byte), "{what} on byte {byte}: glyph {g:?}");
                let x = g.origin.x + g.advance * 0.25;
                assert_eq!(hit_byte(&l, Point::new(x, l.lines[0].baseline)), g.byte, "{what} on byte {byte}: a click before glyph {}", g.byte);
            }
        }
    }
    // The V keeps its own baseline shift.
    let l = layout(db(), &avav(1, |s| s.baseline_shift = 5.0));
    let y: Vec<f64> = l.glyphs.iter().map(|g| g.xf.as_coeffs()[5]).collect();
    assert!((y[0] - y[1] - 5.0).abs() < 1e-9 && y[0] == y[2] && y[0] == y[3], "{y:?}");
    // A V with 60 pt leading on the second line sets that line 60 pt below the first.
    let mut t = TextObject::point(Point::ZERO, "AVAV\nAVAV", style(40.0));
    edit::style_range(&mut t.runs, 6, 7, |s| s.leading = Some(60.0));
    let l = layout(db(), &t);
    assert!((l.lines[1].baseline - l.lines[0].baseline - 60.0).abs() < 1e-9, "{:?}", l.lines);
}

#[test]
fn turned_letters_and_spaces_take_the_projected_cell() {
    use vectorcraft_doc::{CharPosition, ScriptMetrics};
    for (src, position) in [
        ("V", CharPosition::Normal),
        (" ", CharPosition::Normal),
        ("ב", CharPosition::Normal),
        ("V", CharPosition::Superscript(ScriptMetrics { size: 50.0, position: 30.0 })),
    ] {
        let st = CharStyle { v_scale: 125.0, position, ..style(40.0) };
        let (scale, _) = position.scale_shift(st.size);
        let flat = layout(db(), &point(src, st.clone()));
        let g = &flat.glyphs[0];
        let face = db().face_by_id(g.font_id).unwrap();
        let center = Point::new(face.advance(g.gid) * 0.5, -face.cap_height() * 0.5);
        assert!((g.xf * g.turn_center).distance(g.xf * center) < 1e-6);
        for angle in [30.0_f64, 90.0, -20.0] {
            let (sin, cos) = angle.to_radians().sin_cos();
            let width = (g.advance * cos).abs() + (st.size * scale * st.v_scale / 100.0 * sin).abs();
            let t = point(src, CharStyle { rotation: angle, ..st.clone() });
            let turned = layout(db(), &t);
            let h = &turned.glyphs[0];
            assert_eq!(h.rtl, src == "ב");
            assert!((h.advance - width).abs() < 1e-6, "{src:?}, {angle}: {}", h.advance);
            assert!((h.width - width).abs() < 1e-6, "{src:?}, {angle}: {}", h.width);
            let expected = Point::new(h.origin.x + width * 0.5, (g.xf * center).y);
            assert!((h.xf * h.turn_center).distance(expected) < 1e-6);
            assert!((h.xf * center).distance(expected) < 1e-6, "{src:?}, {angle}: {:?}", h.xf * center);
            assert!((h.xf * h.pivot).distance(h.xf * Point::ZERO) < 1e-6);
        }
    }
}

#[test]
fn rotated_clusters_use_their_own_advances() {
    let st = CharStyle { font_family: "Source Sans 3".into(), ..style(40.0) };
    let flat = layout(db(), &point("AV", st.clone()));
    let bare = layout(db(), &point("AV", CharStyle { kerning: Some(0.0), ..st.clone() }));
    assert!((bare.glyphs[0].advance - flat.glyphs[0].advance).abs() > 0.1);
    let angle = 30.0_f64;
    let (sin, cos) = angle.to_radians().sin_cos();
    let projected = |width: f64| (width * cos).abs() + (st.size * sin).abs();
    let turned = layout(db(), &point("AV", CharStyle { rotation: angle, ..st.clone() }));
    for (g, u) in turned.glyphs.iter().zip(&bare.glyphs) {
        assert!((g.advance - projected(u.advance)).abs() < 1e-6);
    }
    let one = layout(db(), &avav(1, |s| s.rotation = 90.0));
    let flat = layout(db(), &avav(1, |_| {}));
    assert_eq!(one.glyphs[0].advance, flat.glyphs[0].advance);
    assert_eq!(one.glyphs[0].xf, flat.glyphs[0].xf);
    assert!((one.glyphs[1].advance - st.size).abs() < 1e-6);
    assert!(one.glyphs[1].xf.as_coeffs()[1].abs() > one.glyphs[1].xf.as_coeffs()[0].abs());
    assert!((one.glyphs[2].origin.x - one.glyphs[1].origin.x - st.size).abs() < 1e-6);
}

/// The font's pair takes 6 pt off the A's advance and moves the V 10 pt left at 100 pt. Both halves
/// stay before a turned character, and both are off after one.
#[test]
fn a_turned_character_keeps_or_drops_both_halves_of_a_pair() {
    use crate::test_fonts::{PAIR_KERNING_FAMILY, pair_kerning_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(pair_kerning_font().unwrap());
    let st = CharStyle { font_family: PAIR_KERNING_FAMILY.into(), ..style(100.0) };
    // The A's advance, and how far the V's turning center is from the middle of its advance.
    let set = |turned: std::ops::Range<usize>| {
        let mut t = point("AV", st.clone());
        edit::style_range(&mut t.runs, turned.start, turned.end, |s| s.rotation = 90.0);
        let l = layout(&db, &t);
        assert_eq!(l.glyphs.len(), 2);
        let v = &l.glyphs[1];
        (l.glyphs[0].advance, (v.xf * v.turn_center).x - v.origin.x - v.advance * 0.5)
    };
    let own = layout(&db, &point("A", st.clone())).glyphs[0].advance;
    for (turned, advance, shift) in [(0..0, own - 6.0, -10.0), (1..2, own - 6.0, -10.0), (0..1, 100.0, 0.0), (0..2, 100.0, 0.0)] {
        let (a, v) = set(turned.clone());
        assert!((a - advance).abs() < 1e-6 && (v - shift).abs() < 1e-6, "{turned:?} turned: {a} and {v}");
    }
    // Two pairs with the first V turned: the V and the A after it are no pair, and both pairs stay.
    let mut t = point("AVAV", st.clone());
    edit::style_range(&mut t.runs, 1, 2, |s| s.rotation = 90.0);
    let l = layout(&db, &t);
    assert_eq!(l.glyphs.len(), 4);
    let drawn = |i: usize| (l.glyphs[i].xf * l.glyphs[i].turn_center).x - l.glyphs[i].origin.x;
    assert!((l.glyphs[0].advance - own + 6.0).abs() < 1e-6 && (l.glyphs[2].advance - own + 6.0).abs() < 1e-6);
    assert!((l.glyphs[1].advance - 100.0).abs() < 1e-6 && (drawn(1) - 40.0).abs() < 1e-6, "{}", drawn(1));
    assert!((drawn(2) - own * 0.5).abs() < 1e-6 && (drawn(3) - l.glyphs[3].advance * 0.5 + 10.0).abs() < 1e-6, "{} {}", drawn(2), drawn(3));
}

/// Pair kerning stays the same in text with more turned characters than are shaped at once, and a
/// turned ß set as SS takes no kerning of its own.
#[test]
fn many_turned_characters_keep_the_pairs_before_them() {
    use crate::test_fonts::{PAIR_KERNING_FAMILY, pair_kerning_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(pair_kerning_font().unwrap());
    let st = CharStyle { font_family: PAIR_KERNING_FAMILY.into(), ..style(100.0) };
    let own = layout(&db, &point("A", st.clone())).glyphs[0].advance;
    let mut t = point("", st.clone());
    let turned = CharStyle { rotation: 90.0, ..st.clone() };
    t.runs = (0..200).flat_map(|_| [("A", &st), ("V", &turned)]).map(|(c, s)| TextRun { text: c.into(), style: s.clone(), inline: None }).collect();
    let l = layout(&db, &t);
    assert_eq!(l.glyphs.len(), 400);
    let wrong: Vec<usize> = (0..400).filter(|&i| (l.glyphs[i].advance - if i % 2 == 0 { own - 6.0 } else { 100.0 }).abs() > 1e-6).collect();
    assert_eq!(wrong, [0usize; 0]);
    let caps = layout(&db, &point("ß", CharStyle { all_caps: true, ..turned }));
    assert_eq!(caps.glyphs.len(), 2);
    assert!((caps.glyphs.iter().map(|g| g.advance).sum::<f64>() - 100.0).abs() < 1e-6);
}

/// A pair that also lifts its second character by 5 pt at 100 pt lifts it when it turns too.
#[test]
fn a_turned_character_keeps_the_rise_of_the_pair_before_it() {
    use crate::test_fonts::{RAISED_PAIR_FAMILY, raised_pair_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(raised_pair_font().unwrap());
    let st = CharStyle { font_family: RAISED_PAIR_FAMILY.into(), ..style(100.0) };
    let center = |text: &str, rotation: f64| {
        let mut t = point(text, st.clone());
        let v = text.len() - 1;
        edit::style_range(&mut t.runs, v, v + 1, |s| s.rotation = rotation);
        let l = layout(&db, &t);
        let g = l.glyphs.iter().find(|g| g.byte == v).unwrap();
        (g.xf * g.turn_center).y
    };
    let alone = center("V", 0.0);
    for rotation in [0.0, 90.0] {
        let y = center("AV", rotation);
        assert!((y - alone + 5.0).abs() < 1e-6, "{rotation}: {y} against {alone}");
    }
}

/// The underline and strikethrough of a run stand off the baseline by the font's metrics and the
/// Baseline Shift, also when the font raises the glyph that the run starts with, upright or turned.
#[test]
fn bars_stay_on_the_baseline_under_a_raised_first_glyph() {
    use crate::test_fonts::{RAISED_PAIR_FAMILY, raised_pair_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(raised_pair_font().unwrap());
    let st = CharStyle { font_family: RAISED_PAIR_FAMILY.into(), ..style(100.0) };
    for (shift, rotation) in [(0.0, 0.0), (7.0, 0.0), (0.0, 90.0), (7.0, 90.0)] {
        let mut t = point("AV", CharStyle { baseline_shift: shift, ..st.clone() });
        edit::style_range(&mut t.runs, 1, 2, |s| (s.underline, s.strikethrough, s.rotation) = (true, true, rotation));
        let l = layout(&db, &t);
        let g = l.glyphs.iter().find(|g| g.byte == 1).unwrap();
        let baseline = l.lines[0].baseline - shift;
        let drawn = (g.xf * g.unturned).translation().y;
        assert!((drawn - baseline + 5.0).abs() < 1e-6, "the font raises the V by 5 pt at {rotation} degrees: {drawn}");
        let face = db.face_by_id(g.font_id).unwrap();
        let tops: Vec<f64> = decorations(&l, &db, &t).iter().map(|(_, bar)| bar.bounding_box().y0).collect();
        let expected = [face.underline.0, face.strikeout.0].map(|offset| baseline - offset * 100.0 / face.units_per_em());
        assert_eq!(tops.len(), 2);
        for (top, want) in tops.iter().zip(expected) {
            assert!((top - want).abs() < 1e-6, "shift {shift}, rotation {rotation}: {top}, want {want}");
        }
    }
}

/// A character whose glyph depends on the next one (`calt`) keeps that glyph when it turns.
#[test]
fn a_turned_character_keeps_its_contextual_glyph() {
    use crate::test_fonts::{SUBSTITUTIONS_IN_TEXT_FAMILY, substitutions_in_text_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(substitutions_in_text_font().unwrap());
    let glyphs = |text: &str, rotation: f64| {
        let mut t = point(text, CharStyle { font_family: SUBSTITUTIONS_IN_TEXT_FAMILY.into(), ..style(40.0) });
        edit::style_range(&mut t.runs, 0, 1, |s| s.rotation = rotation);
        layout(&db, &t).glyphs.iter().map(|g| g.gid).collect::<Vec<_>>()
    };
    let flat = glyphs("ab", 0.0);
    assert_eq!(flat.len(), 2);
    assert_ne!(flat[0], glyphs("a", 0.0)[0], "`calt` changes an a before b");
    assert_eq!(glyphs("ab", 90.0), flat);
}

/// A width that a feature other than pair kerning sets counts in the turning center of an unturned
/// character, which stays where it is as the character starts to turn.
#[test]
fn the_turning_center_keeps_the_widths_that_features_set() {
    use crate::test_fonts::{PROPORTIONAL_PAIR_FAMILY, proportional_pair_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(proportional_pair_font().unwrap());
    let lay = |proportional_metrics: bool, rotation: f64| {
        let st = CharStyle { font_family: PROPORTIONAL_PAIR_FAMILY.into(), proportional_metrics, rotation, ..style(100.0) };
        layout(&db, &point("AV", st))
    };
    let (plain, flat, turned) = (lay(false, 0.0), lay(true, 0.0), lay(true, 1e-6));
    let (g, h) = (&flat.glyphs[0], &turned.glyphs[0]);
    assert!((plain.glyphs[0].advance - g.advance - 6.0).abs() < 1e-6, "`palt` narrows the A");
    let center = g.xf * g.turn_center;
    assert!((center.x - g.origin.x - g.advance * 0.5).abs() < 1e-6, "{center:?}");
    assert!(center.distance(h.xf * h.turn_center) < 1e-4, "{center:?}");
    // Turning the A alone leaves out pair kerning, not the 10 pt that `palt` moves the V.
    let mut t = point("AV", CharStyle { font_family: PROPORTIONAL_PAIR_FAMILY.into(), proportional_metrics: true, ..style(100.0) });
    edit::style_range(&mut t.runs, 0, 1, |s| s.rotation = 90.0);
    let l = layout(&db, &t);
    assert_eq!(l.glyphs.len(), 2);
    assert!(((l.glyphs[1].xf * Point::ZERO).x - l.glyphs[1].origin.x + 10.0).abs() < 1e-6);
}

#[test]
fn a_base_and_its_mark_turn_together() {
    let st = CharStyle { font_family: "Source Sans 3".into(), kerning: Some(0.0), ..style(40.0) };
    let mut t = point("x\u{301}", st);
    let flat = layout(db(), &t);
    assert_eq!(flat.glyphs.len(), 2);
    assert!(flat.glyphs.iter().all(|g| g.byte == 0 && g.gid != 0));
    t.runs[0].style.rotation = 30.0;
    let turned = layout(db(), &t);
    assert_eq!(turned.glyphs.len(), 2);
    let rotation = Affine::rotate(-30.0_f64.to_radians());
    let delta = |lay: &TextLayout| lay.glyphs[1].xf * Point::ZERO - lay.glyphs[0].xf * Point::ZERO;
    assert!((delta(&turned) - (rotation * (Point::ZERO + delta(&flat)) - Point::ZERO)).hypot() < 1e-6);
}

#[test]
fn vertical_characters_keep_their_advance_when_turned() {
    let mut t = point("AVあ ", style(40.0));
    t.vertical = true;
    let flat = layout(db(), &t);
    t.runs[0].style.rotation = 30.0;
    let turned = layout(db(), &t);
    let advances = |l: &TextLayout| l.glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    assert_eq!(advances(&flat), advances(&turned));
}

/// Baseline shift moves the turned cluster across its line.
#[test]
fn baseline_shift_moves_a_rotated_character_across_its_line() {
    let slanted = craft_geom::PathData::from_bezpath(&kurbo::Line::new((0.0, 0.0), (300.0, -300.0)).to_path(1e-3));
    for on_path in [false, true] {
        for rotation in [0.0, 45.0, 85.0, 90.0, 95.0, -90.0] {
            let at = |shift: f64| {
                let mut t = avav(1, |s| {
                    s.rotation = rotation;
                    s.baseline_shift = shift;
                });
                if on_path {
                    t.kind = TextKind::OnPath { path: slanted.clone(), start: 0.0, end: None };
                }
                layout(db(), &t)
            };
            let (plain, shifted) = (at(0.0), at(10.0));
            let pen = |l: &TextLayout, byte: usize| l.glyphs.iter().find(|g| g.byte == byte).map(|g| g.xf * Point::ZERO).unwrap();
            let v = plain.glyphs.iter().find(|g| g.byte == 1).unwrap();
            let up = kurbo::Vec2::new(v.angle.sin(), -v.angle.cos());
            let moved = pen(&shifted, 1) - pen(&plain, 1);
            assert!((moved - up * 10.0).hypot() < 1e-6, "on a path {on_path}, {rotation}°: {moved:?}, up {up:?}");
            for byte in [0, 2, 3] {
                assert!((pen(&shifted, byte) - pen(&plain, byte)).hypot() < 1e-6, "on a path {on_path}, {rotation}°: byte {byte} moved");
            }
            let g = shifted.glyphs.iter().find(|g| g.byte == 1).unwrap();
            let face = db().face_by_id(g.font_id).unwrap();
            let em = style(40.0).size / face.units_per_em();
            let width = face.advance(g.gid) * em;
            let cap = face.cap_height() * em * 0.5;
            let axes = Affine::translate(v.origin.to_vec2()) * Affine::rotate(v.angle);
            let cell = if rotation == 0.0 { width } else { g.advance };
            let expected =
                axes * Affine::translate((cell * 0.5, -10.0 - cap)) * Affine::rotate(-rotation.to_radians()) * Point::new(-width * 0.5, cap);
            let drawn_pen = g.xf * g.pivot;
            assert!(drawn_pen.distance(expected) < 1e-6, "on a path {on_path}, {rotation}: {drawn_pen:?} vs {expected:?}");
            let unrotated = layout(db(), &{
                let mut t = avav(1, |s| s.baseline_shift = 10.0);
                if on_path {
                    t.kind = TextKind::OnPath { path: slanted.clone(), start: 0.0, end: None };
                }
                t
            });
            let u = unrotated.glyphs.iter().find(|g| g.byte == 1).unwrap();
            let along = kurbo::Vec2::new(g.angle.cos(), g.angle.sin());
            let shift = if rotation == 0.0 { 0.0 } else { (g.advance - width) * 0.5 };
            let expected = Affine::translate(g.origin - u.origin + along * shift) * u.xf;
            let (a, b) = ((g.xf * g.unturned).as_coeffs(), expected.as_coeffs());
            let diffs: Vec<f64> = a.iter().zip(b).map(|(a, b)| (a - b).abs()).collect();
            assert_eq!(diffs.len(), 6, "on a path {on_path}, {rotation}°: {a:?} vs {b:?}");
            assert!(diffs.iter().all(|&d| d < 1e-6), "on a path {on_path}, {rotation}°: {a:?} vs {b:?}");
        }
    }
}

#[test]
fn tracking_or_kerning_on_one_character_keeps_the_kerning_before_it() {
    let plain = pens(&TextObject::point(Point::ZERO, "AVAV", style(40.0)));
    let unkerned = pens(&TextObject::point(Point::ZERO, "AVAV", CharStyle { kerning: Some(0.0), ..style(40.0) }));
    // Tracking of 50/1000 em on the V adds 2 pt after it and leaves the font's kerning on both sides.
    let tracked = pens(&avav(1, |s| s.tracking = 50.0));
    assert_eq!(tracked[0], plain[0], "the A keeps its kerning with the V");
    assert!((tracked[1].2 - (plain[1].2 + 2.0)).abs() < 1e-9, "{tracked:?} {plain:?}");
    // Manual kerning of 100/1000 em on the V sets the space between the V and the A after it, in
    // place of the font's; the A before the V keeps the font's kerning with it.
    let kerned = pens(&avav(1, |s| s.kerning = Some(100.0)));
    assert_eq!(kerned[0], plain[0], "the A keeps its kerning with the V");
    assert!((kerned[1].2 - (unkerned[1].2 + 4.0)).abs() < 1e-9, "{kerned:?} {unkerned:?}");
    assert!((kerned[2].1 - (plain[1].1 + unkerned[1].2 + 4.0)).abs() < 1e-9, "{kerned:?}");
    assert_eq!((kerned[2].2, kerned[3].2), (plain[2].2, plain[3].2), "the A and V after it keep their kerning");
}

/// Checks that tracking on the first or second letter of the "AVAV" in `plain` (one run), just past
/// the limit at which it drops standard ligatures, changes that letter's advance by the tracking
/// and no other: the letter keeps the font's kerning on both of its sides.
fn assert_tracking_past_the_ligature_limits_keeps_kerning(plain: &TextObject) {
    let advances = |t: &TextObject| {
        let mut advances: Vec<(usize, f64)> = layout(db(), t).glyphs.iter().map(|g| (g.byte, g.advance)).collect();
        advances.sort_by_key(|a| a.0);
        advances
    };
    let restyled = |byte: usize, restyle: &dyn Fn(&mut CharStyle)| {
        let mut t = plain.clone();
        edit::style_range(&mut t.runs, byte, byte + 1, restyle);
        advances(&t)
    };
    let kerned = advances(plain);
    let (tight, loose) = LIGATURE_TRACKING_LIMITS;
    let first = plain.runs[0].text.find("AVAV").unwrap();
    for byte in [first, first + 1] {
        assert_ne!(restyled(byte, &|s| s.kerning = Some(0.0)), kerned, "the font kerns the letter at {byte} with the next");
        for tracking in [tight - 1.0, loose + 1.0] {
            let tracked = restyled(byte, &|s| s.tracking = tracking);
            assert_eq!(tracked.len(), kerned.len());
            for (own, before) in tracked.iter().zip(&kerned) {
                let added = if own.0 == byte { tracking / 1000.0 * plain.runs[0].style.size } else { 0.0 };
                assert_eq!(own.0, before.0);
                assert!((own.1 - before.1 - added).abs() < 1e-9, "tracking {tracking} on byte {byte}: {tracked:?}, untracked {kerned:?}");
            }
        }
    }
}

#[test]
fn tracking_past_the_ligature_limits_keeps_kerning() {
    assert_tracking_past_the_ligature_limits_keeps_kerning(&TextObject::point(Point::ZERO, "AVAV", style(100.0)));
}

#[test]
fn tracking_past_the_ligature_limits_keeps_kerning_right_to_left() {
    // A right-to-left override, which sets the letters after it right to left.
    let t = TextObject::point(Point::ZERO, "\u{202E}AVAV", style(100.0));
    let letters: Vec<bool> = layout(db(), &t).glyphs.iter().filter(|g| g.byte >= '\u{202E}'.len_utf8()).map(|g| g.rtl).collect();
    assert_eq!(letters, [true; 4], "the letters are set right to left");
    assert_tracking_past_the_ligature_limits_keeps_kerning(&t);
}

#[test]
fn tracking_past_the_ligature_limits_keeps_kerning_in_vertical_type() {
    let mut t = TextObject::point(Point::ZERO, "AVAV", style(100.0));
    t.vertical = true;
    assert_tracking_past_the_ligature_limits_keeps_kerning(&t);
}

#[test]
fn tracking_past_the_ligature_limits_drops_the_ligatures_of_its_own_characters_only() {
    let serif = CharStyle { font_family: "Source Serif 4".into(), ..style(20.0) };
    // Each glyph's source byte and length, in "fifi" with `restyle` on the bytes `range`.
    let set = |range: std::ops::Range<usize>, restyle: &dyn Fn(&mut CharStyle)| {
        let mut t = TextObject::point(Point::ZERO, "fifi", serif.clone());
        edit::style_range(&mut t.runs, range.start, range.end, restyle);
        layout(db(), &t).glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>()
    };
    let (tight, loose) = LIGATURE_TRACKING_LIMITS;
    for tracking in [tight - 1.0, loose + 1.0] {
        let track = |s: &mut CharStyle| s.tracking = tracking;
        assert_eq!(set(0..2, &track), [(0, 1), (1, 1), (2, 2)], "{tracking} on the first fi");
        assert_eq!(set(2..4, &track), [(0, 2), (2, 1), (3, 1)], "{tracking} on the second fi");
        assert_eq!(set(0..1, &track), [(0, 1), (1, 1), (2, 2)], "{tracking} on the first f: no ligature across its end");
        assert_eq!(set(1..2, &track), [(0, 1), (1, 1), (2, 2)], "{tracking} on the first i: no ligature across its start");
        let explicit = |s: &mut CharStyle| {
            s.tracking = tracking;
            s.features = vec!["liga".into()];
        };
        assert_eq!(set(0..2, &explicit), [(0, 2), (2, 2)], "{tracking} on the first fi with ligatures turned on");
        assert_eq!(set(0..1, &explicit), [(0, 1), (1, 1), (2, 2)], "{tracking} on an f with ligatures turned on: none across its end");
    }
}

#[test]
fn manual_kerning_after_a_small_caps_break_replaces_the_fonts_kerning() {
    // Small Caps shapes the lowercase a apart from "AVA", which has manual kerning while the a has
    // the font's: "AVA" is set as it is when all of the text has manual kerning.
    let caps = CharStyle { small_caps: Some(70.0), ..style(40.0) };
    let mut mixed = TextObject::point(Point::ZERO, "aAVA", caps.clone());
    edit::style_range(&mut mixed.runs, 1, 4, |s| s.kerning = Some(0.0));
    let manual = TextObject::point(Point::ZERO, "aAVA", CharStyle { kerning: Some(0.0), ..caps });
    let advances = |t: &TextObject| pens(t).into_iter().filter(|g| g.0 > 0).map(|g| g.2).collect::<Vec<_>>();
    assert_eq!(advances(&mixed), advances(&manual));
}

#[test]
fn manual_kerning_replaces_both_halves_of_the_fonts_pair_after_it() {
    use crate::test_fonts::{PAIR_KERNING_FAMILY, pair_kerning_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(pair_kerning_font().unwrap());
    // 100 pt in a 1000-unit font: the pair takes 6 pt off the A's advance and moves the V 10 pt left.
    let st = CharStyle { font_family: PAIR_KERNING_FAMILY.into(), ..style(100.0) };
    // Each A's advance and how far the V after it is drawn from its pen position, in `text` with
    // manual kerning on the bytes `manual`.
    let set = |text: &str, manual: std::ops::Range<usize>| {
        let mut t = TextObject::point(Point::ZERO, text, st.clone());
        edit::style_range(&mut t.runs, manual.start, manual.end, |s| s.kerning = Some(0.0));
        let l = layout(&db, &t);
        let g = |c: char| l.glyphs.iter().filter(move |g| text[g.byte..].starts_with(c));
        g('A').zip(g('V')).map(|(a, v)| (a.advance, v.xf.as_coeffs()[4] - v.origin.x)).collect::<Vec<_>>()
    };
    let (kerned, unkerned) = (set("AV", 0..0)[0], set("AV", 0..2)[0]);
    assert!((unkerned.0 - kerned.0 - 6.0).abs() < 1e-9 && (unkerned.1 - kerned.1 - 10.0).abs() < 1e-9, "{kerned:?} {unkerned:?}");
    assert_eq!(set("AV", 0..1), [unkerned], "manual kerning on the A turns off the whole A-V pair");
    assert_eq!(set("AV", 1..2), [kerned], "manual kerning on the V keeps the A-V pair");
    assert_eq!(set("HAV", 0..1), [kerned], "manual kerning on the H before them keeps the A-V pair");
    assert_eq!(set("AVAV", 1..4), [kerned, unkerned], "manual kerning from the first V on: the second pair is off");
    assert_eq!(set("HAV", 1..3), [unkerned], "manual kerning on the last two letters turns off their pair");
    assert_eq!(set("AV\u{301}", 1..4), [kerned], "manual kerning on a V with a combining accent keeps the A-V pair");
    // An ß in All Caps is set as SS: with manual kerning on it, the font's S-S pair is off.
    let caps = |manual: std::ops::Range<usize>| {
        let mut t = TextObject::point(Point::ZERO, "Aß", CharStyle { all_caps: true, ..st.clone() });
        edit::style_range(&mut t.runs, manual.start, manual.end, |s| s.kerning = Some(0.0));
        let l = layout(&db, &t);
        l.glyphs.iter().filter(|g| g.byte == 1).map(|g| (g.advance, g.xf.as_coeffs()[4] - g.origin.x)).collect::<Vec<_>>()
    };
    let (auto, manual) = (caps(0..0), caps(0..3));
    assert_eq!(auto.len(), 2);
    assert_ne!(auto, manual, "the font kerns S-S");
    assert_eq!(caps(1..3), manual, "manual kerning on the ß turns off the S-S pair");
}

#[test]
fn a_size_change_still_shapes_the_character_apart() {
    let plain = pens(&TextObject::point(Point::ZERO, "AVAV", style(40.0)));
    let unkerned = pens(&TextObject::point(Point::ZERO, "AVAV", CharStyle { kerning: Some(0.0), ..style(40.0) }));
    let larger = pens(&avav(1, |s| s.size = 41.0));
    assert_eq!(larger[0], unkerned[0], "a V of another size is shaped on its own: {larger:?}");
    assert_ne!(larger[0], plain[0]);
}

#[test]
fn a_ligature_does_not_span_a_change_of_paint() {
    let serif = CharStyle { font_family: "Source Serif 4".into(), ..style(20.0) };
    let glyphs = |byte: Option<usize>| {
        let mut t = TextObject::point(Point::ZERO, "ofit", serif.clone());
        if let Some(byte) = byte {
            edit::style_range(&mut t.runs, byte, byte + 1, |s| s.fill = Default::default());
        }
        layout(db(), &t).glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>()
    };
    let fi = vec![(0, 1), (1, 2), (3, 1)];
    assert_eq!(glyphs(None), fi, "fi ligature in unstyled text");
    assert_eq!(glyphs(Some(0)), fi, "a restyled o leaves the fi ligature");
    assert_eq!(glyphs(Some(3)), fi, "a restyled t leaves the fi ligature");
    assert_eq!(glyphs(Some(2)), vec![(0, 1), (1, 1), (2, 1), (3, 1)], "an i in another paint is a glyph of its own");
}

// ---------- performance ----------

#[test]
fn layout_10k_area_text_takes_work_in_proportion_to_its_length() {
    for (justify, composer) in
        [(Justify::JustifyLeft, Composer::EveryLine), (Justify::Left, Composer::EveryLine), (Justify::Left, Composer::SingleLine)]
    {
        // The steps (shaping, line breaking, composing) of `chars` characters, hyphenated.
        let work = |chars: usize| {
            let text: String = COPY.chars().cycle().take(chars).collect();
            let mut t = area(&text, style(10.0), Rect::new(0.0, 0.0, 400.0, 20_000.0), justify);
            t.para.hyphenate = true;
            t.para.composer = composer;
            let before = crate::layout::layout_work();
            assert!(!layout(db(), &t).overflow);
            crate::layout::layout_work() - before
        };
        let (half, whole) = (work(5_000), work(10_000));
        eprintln!("layout of 10k chars ({justify:?}, {composer:?}, hyphenated): {whole} steps; 5k: {half}");
        assert!(whole <= half * 5 / 2, "{justify:?} {composer:?}: 5,000 characters: {half} steps; 10,000: {whole}");
        assert!(whole <= 10_000 * super::MAX_LAYOUT_STEPS_PER_CHAR, "{justify:?} {composer:?}: 10,000 characters: {whole} steps");
    }
}

/// Proportional Metrics (#966): in horizontal type full-width glyphs take the font's proportional
/// widths (`palt`), and Japanese composition takes nothing more off the punctuation `palt`
/// re-spaced (the flush bracket at a paragraph's start, consecutive punctuation, half width at a
/// line's end); punctuation it leaves full width is trimmed as before (vertical type: see
/// `tests_vertical`). Needs craft-fonts' Shippori Mincho, whose `palt` covers kana and most brackets but not
/// 〘〙 (skipped without it).
#[test]
fn proportional_metrics_set_full_width_glyphs_on_their_proportional_widths() {
    use vectorcraft_doc::Mojikumi;
    if db().face("Shippori Mincho", "Regular").is_none_or(|f| f.family != "Shippori Mincho") {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let st = |on: bool| CharStyle { size: 20.0, font_family: "Shippori Mincho".into(), proportional_metrics: on, ..CharStyle::default() };
    // Right-aligned in a frame ten ems wide, so a line's end trim moves the line.
    let lay = |text: &str, on: bool, m: Mojikumi| {
        let mut t = area(text, st(on), Rect::new(0.0, 0.0, 200.0, 200.0), Justify::Right);
        t.para.mojikumi = m;
        layout(db(), &t)
    };
    let adv = |l: &TextLayout| l.glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    let x0 = |l: &TextLayout| l.glyphs.iter().map(|g| g.outline.bounding_box().x0).collect::<Vec<_>>();
    let near = |a: &[f64], b: &[f64]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.01);
    let off = adv(&lay("「あ漢」", false, Mojikumi::None));
    let on = adv(&lay("「あ漢」", true, Mojikumi::None));
    assert!(off.iter().all(|a| (a - 20.0).abs() < 0.01), "{off:?}");
    assert!(on[0] < 15.0 && on[1] < 19.0 && on[3] < 15.0, "kana and brackets narrower: {on:?}");
    assert!((on[2] - 20.0).abs() < 0.01, "the kanji keeps its em: {on:?}");
    // Re-spaced punctuation: Line-end Punctuation Half Width changes nothing, at the paragraph's
    // start (「), between punctuation (」、) or at the line's end (」).
    for text in ["「あ」、漢", "漢「あ」"] {
        let (half, none) = (lay(text, true, Mojikumi::LineEndHalf), lay(text, true, Mojikumi::None));
        assert!(near(&adv(&half), &adv(&none)), "{text}: {:?} {:?}", adv(&half), adv(&none));
        assert!(near(&x0(&half), &x0(&none)), "{text}: {:?} {:?}", x0(&half), x0(&none));
    }
    // Punctuation `palt` leaves full width: flush at the paragraph's start, half width at the end.
    let (half, none) = (lay("〘あ〙", true, Mojikumi::LineEndHalf), lay("〘あ〙", true, Mojikumi::None));
    assert!((none.glyphs[0].advance - 20.0).abs() < 0.01 && (half.glyphs[0].advance - 10.0).abs() < 0.01, "{:?}", adv(&half));
    let moved = x0(&half)[1] - x0(&none)[1];
    assert!((moved - 10.0).abs() < 0.01, "〙's empty half goes past the line's end: あ moved {moved}");
}

#[test]
fn mojikumi_trim_keeps_a_rotated_opening_bracket_on_its_line() {
    use vectorcraft_doc::Mojikumi;
    if db().face("Shippori Mincho", "Regular").is_none_or(|f| f.family != "Shippori Mincho") {
        eprintln!("skipped: Shippori Mincho is not in CRAFT_FONTS_DIR");
        return;
    }
    let lay = |rotation, mojikumi| {
        let st = CharStyle { font_family: "Shippori Mincho".into(), size: 20.0, rotation, ..Default::default() };
        let mut t = area("「あ", st, Rect::new(0.0, 0.0, 200.0, 200.0), Justify::Left);
        t.para.mojikumi = mojikumi;
        layout(db(), &t)
    };
    for rotation in [0.0_f64, 45.0, 90.0, -90.0] {
        let (plain, trimmed) = (lay(rotation, Mojikumi::None), lay(rotation, Mojikumi::LineEndHalf));
        let (a, b) = (&plain.glyphs[0], &trimmed.glyphs[0]);
        let (sin, cos) = rotation.to_radians().sin_cos();
        let width = 20.0 * (cos.abs() + sin.abs());
        assert!((a.advance - width).abs() < 0.01 && (b.advance - (width - 10.0)).abs() < 0.01, "full-width bracket fixture");
        let shift = b.xf * Point::ZERO - a.xf * Point::ZERO;
        assert!((shift.x + 10.0).abs() < 0.01 && shift.y.abs() < 0.01, "{rotation} degrees: {shift:?}");
    }
}

/// The arrows pass a Thai consonant with its vowel and tone marks whole (น้ำ: no, mai tho, sara am),
/// as an accented letter written with a combining mark; plain text moves a character at a time.
#[test]
fn caret_moves_over_whole_clusters() {
    let s = "กน\u{0E49}\u{0E33}e\u{0301}x";
    let stops: Vec<usize> = std::iter::successors(Some(0), |&i| (i < s.len()).then(|| edit::next_cluster(s, i))).collect();
    assert_eq!(stops, [0, 3, 12, 15, 16]);
    assert_eq!(edit::cluster_starts(s).collect::<Vec<_>>(), [0, 3, 12, 15]);
    let back: Vec<usize> = std::iter::successors(Some(s.len()), |&i| (i > 0).then(|| edit::prev_cluster(s, i))).collect();
    assert_eq!(back, [16, 15, 12, 3, 0]);
    // Inside a cluster (a caret left there by a click), the arrows go to its edges.
    assert_eq!((edit::prev_cluster(s, 6), edit::next_cluster(s, 6)), (3, 12));
    assert_eq!((edit::next_cluster("", 0), edit::prev_cluster("ab", 99)), (0, 1));
}

/// Word steps and double-click stop between Thai words, which no space separates: ภาษา|ไทย|ง่าย.
#[test]
fn thai_words_are_words_to_the_caret() {
    let s = "ภาษาไทยง่าย ok";
    let (thai, easy) = ("ภาษา".len(), "ภาษาไทย".len());
    let end = "ภาษาไทยง่าย".len();
    assert_eq!(edit::next_word(s, 0), thai);
    assert_eq!(edit::next_word(s, thai), easy);
    assert_eq!(edit::next_word(s, easy), end);
    assert_eq!(edit::prev_word(s, end), easy);
    assert_eq!(edit::prev_word(s, easy), thai);
    assert_eq!(edit::prev_word(s, thai), 0);
    assert_eq!(edit::word_at(s, thai + 3), thai..easy, "double-click inside ไทย");
    assert_eq!(edit::word_at(s, 0), 0..thai);
    // Latin keeps its words.
    assert_eq!(edit::word_at(s, s.len() - 1), end + 1..s.len());
    assert_eq!(edit::next_word("hello world", 0), 5);
}

#[test]
fn soft_return_breaks_line_without_new_paragraph() {
    let mut t = TextObject::point(Point::ZERO, "Line 1\u{2028}Line 2", style(12.0));
    t.para.space_before = 20.0;
    t.para.space_after = 20.0;
    let lay = layout(db(), &t);
    assert_eq!(lay.lines.len(), 2, "broken into two lines");
    let l0 = &lay.lines[0];
    let l1 = &lay.lines[1];
    let line_gap = l1.baseline - l0.baseline;
    assert!((line_gap - 12.0 * 1.2).abs() < 1.0, "normal line leading: {line_gap}");
    assert_eq!(&t.plain_text()[l0.start..l0.end], "Line 1\u{2028}");
    assert_eq!(&t.plain_text()[l1.start..l1.end], "Line 2");
}

/// A line ending in a soft return is justified as a wrapped line is: only the paragraph's last
/// line keeps its alignment. Illustrator's own layout in a user's `.ai` (used locally, not
/// committed) spreads such lines to the frame's edge.
#[test]
fn soft_return_in_justified_text_spreads_like_a_wrapped_line() {
    let frame = Rect::new(0.0, 0.0, 300.0, 200.0);
    let text = "A line of a few words\u{2028}and the last line.";
    for justify in [Justify::JustifyLeft, Justify::JustifyCenter, Justify::JustifyRight] {
        let lay = layout(db(), &area(text, style(12.0), frame, justify));
        assert_eq!(lay.lines.len(), 2);
        let (l0, l1) = (&lay.lines[0], &lay.lines[1]);
        assert!((l0.x0 - frame.x0).abs() < 1e-6 && (l0.x1 - frame.x1).abs() < 1e-6, "{justify:?}: {l0:?}");
        assert!(l1.x1 - l1.x0 < 200.0, "{justify:?}: the last line isn't justified: {l1:?}");
        // A soft return ending the paragraph: the empty line after it is the last one, so the line
        // it ends is justified too.
        let lay = layout(db(), &area("A line of a few words\u{2028}", style(12.0), frame, justify));
        let l0 = lay.lines.first().unwrap();
        assert!((l0.x0 - frame.x0).abs() < 1e-6 && (l0.x1 - frame.x1).abs() < 1e-6, "{justify:?}, trailing soft return: {l0:?}");
    }
    // Aligned type stays aligned.
    let lay = layout(db(), &area(text, style(12.0), frame, Justify::Left));
    assert!(lay.lines[0].x1 < frame.x1 - 100.0);
}

#[test]
fn soft_return_in_list_does_not_repeat_marker() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let mut t = area("First line\u{2028}Continuation line", style(12.0), Rect::new(0.0, 0.0, 300.0, 200.0), Justify::Left);
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    let lay = layout(db(), &t);
    assert_eq!(lay.lines.len(), 2);
    let l0_glyphs = &lay.glyphs[lay.lines[0].glyph_start..lay.lines[0].glyph_end];
    let l1_glyphs = &lay.glyphs[lay.lines[1].glyph_start..lay.lines[1].glyph_end];
    assert!(l0_glyphs.iter().any(|g| g.len == 0), "line 0 has bullet marker");
    assert!(!l1_glyphs.iter().any(|g| g.len == 0), "continuation line does not have bullet marker");
}

#[test]
fn trailing_soft_return_creates_empty_continuation_line() {
    let t = TextObject::point(Point::ZERO, "Line 1\u{2028}", style(12.0));
    let lay = layout(db(), &t);
    assert_eq!(lay.lines.len(), 2, "trailing soft return produces a second empty line");
    assert_eq!(lay.line_of(t.plain_text().len()), 1, "caret at end sits on the new line");
}

#[test]
fn soft_return_breaks_line_even_inside_no_break() {
    let mut st = style(12.0);
    st.no_break = true;
    let t = area("First\u{2028}Second", st, Rect::new(0.0, 0.0, 300.0, 200.0), Justify::Left);
    let lay = layout(db(), &t);
    assert_eq!(lay.lines.len(), 2, "soft return honors line break despite no_break");
}

/// An East Asian glyph form (the Glyphs panel menu's Traditional Forms, JIS 78 Forms, …) draws
/// the characters with the font's glyphs of that form, and Default with its default glyphs. Needs
/// craft-fonts' BIZ UDMincho, which has traditional, expert, JIS 78, 83 and 90, full-width and
/// half-width forms and no JIS 04 forms (skipped without it). A form on one character of a run
/// changes that character only.
#[test]
fn glyph_forms_draw_the_fonts_east_asian_forms() {
    use vectorcraft_doc::GlyphForm;
    const FAMILY: &str = "BIZ UDMincho";
    if db().face(FAMILY, "Regular").is_none_or(|f| f.family != FAMILY) {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let st = |form| CharStyle { size: 20.0, font_family: FAMILY.into(), glyph_form: form, ..CharStyle::default() };
    let glyphs = |text: &str, form| layout(db(), &TextObject::point(Point::ZERO, text, st(form))).glyphs;
    let gids = |text: &str, form| glyphs(text, form).iter().map(|g| g.gid).collect::<Vec<_>>();
    for (form, text) in
        [(GlyphForm::Traditional, "亜"), (GlyphForm::Expert, "唖"), (GlyphForm::Jis78, "唖"), (GlyphForm::Jis83, "芦"), (GlyphForm::Jis90, "芦")]
    {
        assert_ne!(gids(text, form), gids(text, GlyphForm::Default), "{form:?} {text}");
    }
    // The font has no JIS 04 forms, so the characters keep their glyphs.
    assert_eq!(gids("亜唖芦", GlyphForm::Jis04), gids("亜唖芦", GlyphForm::Default));
    // Full-width Latin takes a whole em, half-width punctuation half of one.
    let advance = |text: &str, form| glyphs(text, form).first().map_or(0.0, |g| g.advance);
    assert!(advance("A", GlyphForm::Default) < 15.0, "{}", advance("A", GlyphForm::Default));
    assert!((advance("A", GlyphForm::FullWidth) - 20.0).abs() < 0.01, "{}", advance("A", GlyphForm::FullWidth));
    assert!((advance("、", GlyphForm::Default) - 20.0).abs() < 0.01, "{}", advance("、", GlyphForm::Default));
    assert!((advance("、", GlyphForm::HalfWidth) - 10.0).abs() < 0.01, "{}", advance("、", GlyphForm::HalfWidth));
    // Traditional Forms on the middle character only.
    let mut t = TextObject::point(Point::ZERO, "亜亜亜", st(GlyphForm::Default));
    edit::style_range(&mut t.runs, 3, 6, |s| s.glyph_form = GlyphForm::Traditional);
    let ids: Vec<u32> = layout(db(), &t).glyphs.iter().map(|g| g.gid).collect();
    let (plain, traditional) = (gids("亜", GlyphForm::Default), gids("亜", GlyphForm::Traditional));
    assert_eq!(ids, [plain[0], traditional[0], plain[0]]);
}

/// Ruby moves by the actual replacement length when endpoints split UTF-8 characters.
#[test]
fn replace_text_normalizes_offsets_before_moving_ruby() {
    for (start, end) in [(0, 0), (1, 1), (2, 1), (99, 99)] {
        let mut t = TextObject::point(Point::ZERO, "漢字", CharStyle::default());
        t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 3, "kan")];
        edit::replace_text(&mut t, start, end, "\n", None);
        assert_eq!(t.plain_text(), if start == 99 { "漢字\n" } else { "\n漢字" });
        let ruby = &t.ruby[0];
        assert_eq!(&t.plain_text()[ruby.start..ruby.end], "漢");
    }
}

#[test]
fn copied_ruby_ignores_invalid_and_partial_base_ranges() {
    let mut t = TextObject::point(Point::ZERO, "abcd", CharStyle::default());
    let valid = vectorcraft_doc::RubySpan::new(1, 3, "reading");
    t.ruby = vec![valid.clone(), vectorcraft_doc::RubySpan::new(0, 2, "partial"), vectorcraft_doc::RubySpan::new(usize::MAX, 0, "invalid")];
    let fragment = crate::edit::copy_range(&t, 1, 3);
    assert_eq!(fragment.text(), "bc");
    assert_eq!(fragment.ruby, [vectorcraft_doc::RubySpan { start: 0, end: 2, ..valid }]);
    assert!(crate::edit::copy_range(&t, 2, 2).ruby.is_empty());
}

/// Copying scales the implicit grid, including the stops beyond an explicit stop.
#[test]
fn fragment_scaling_keeps_default_tab_positions() {
    for explicit in [false, true] {
        let mut t = TextObject::point(Point::ZERO, "\tb\tc\td", style(12.0));
        if explicit {
            t.para.tabs.push(vectorcraft_doc::TabStop { position: 20.0, align: Default::default(), leader: String::new(), align_on: '.' });
        }
        t.xf = Affine::scale(2.0);
        let f = edit::copy_range(&t, 0, usize::MAX);
        let shown = t.fragment_to_document(f.clone());
        let mut pasted = TextObject::point(Point::ZERO, "", style(12.0));
        pasted.runs = shown.runs.clone();
        pasted.set_paragraph_styles(shown.paras.clone());
        let positions = |t: &TextObject| {
            layout(db(), t).glyphs.iter().filter(|g| g.len > 0 && (g.byte == 1 || g.byte == 3 || g.byte == 5)).map(|g| g.origin.x).collect::<Vec<_>>()
        };
        let original = positions(&t);
        let copied = positions(&pasted);
        assert_eq!(original.len(), 3);
        assert_eq!(copied.len(), original.len());
        for (a, b) in original.iter().zip(&copied) {
            assert!((a * 2.0 - b).abs() < 1e-6, "{original:?} -> {copied:?}");
        }
        // The implicit interval also controls wrapping, not only final tab placement.
        pasted.kind = TextKind::Area { frame: PathData::from_bezpath(&kurbo::Rect::new(0.0, 0.0, 140.0, 300.0).to_path(0.1)) };
        let scaled_lines = layout(db(), &pasted).lines.len();
        pasted.para.default_tab_interval = None;
        assert!(scaled_lines > layout(db(), &pasted).lines.len(), "the larger implicit grid wraps sooner");
        assert_eq!(t.fragment_from_document(shown), f);
        t.xf = Affine::IDENTITY;
        assert_eq!(t.fragment_to_document(f.clone()), f);
        t.xf = Affine::scale(0.0);
        assert_eq!(t.fragment_to_document(f.clone()), f);
    }
}

/// #14504: Scale Text Attributes keeps the shape and the place of characters that a Horizontal Scale
/// would draw another way than the object's stretch does: the stretch stays on the object. Other
/// characters take it.
#[test]
fn scale_text_attributes_keeps_the_shape_of_turned_characters() {
    let turned = |rotation: f64| CharStyle { rotation, ..style(40.0) };
    let mut one = point("Rotate AV", style(40.0));
    edit::style_range(&mut one.runs, 2, 3, |s| s.rotation = 25.0);
    let optical = CharStyle { optical_kerning: true, ..style(40.0) };
    let cases = [
        ("a quarter turn", point("Rotate AV", turned(90.0)), true),
        ("a slight turn", point("Rotate AV", turned(-30.0)), true),
        ("one turned letter", one, true),
        ("in a frame", area(LOREM, CharStyle { size: 14.0, ..turned(30.0) }, Rect::new(0.0, 0.0, 200.0, 300.0), Justify::Left), true),
        ("optical kerning", point("Office AVATAR To", optical), true),
        ("upside down", point("Rotate AV", turned(180.0)), false),
        ("not turned", point("Rotate AV", style(40.0)), false),
    ];
    // Two points of each glyph on the page.
    let on_page = |t: &TextObject| -> Vec<Point> {
        layout(db(), t).glyphs.iter().flat_map(|g| [Point::ZERO, Point::new(400.0, 700.0)].map(|p| t.xf * (g.xf * p))).collect()
    };
    let mut moved = vec![];
    for (name, t, keeps) in cases {
        for xf in [
            Affine::scale_non_uniform(4.0, 2.0),
            Affine::rotate(0.4) * Affine::skew(0.3, 0.0) * Affine::scale_non_uniform(-0.9, 1.5),
            Affine::rotate(0.4) * Affine::scale(1.5),
        ] {
            let mut t = TextObject { xf, ..t.clone() };
            let (before, was) = (on_page(&t), t.style_scale().unwrap());
            assert_eq!(t.try_scale_text_attributes(), Ok(true), "{name}");
            let after = on_page(&t);
            assert_eq!(after.len(), before.len(), "{name}");
            let apart = before.iter().zip(&after).map(|(a, b)| a.distance(*b)).fold(0.0, f64::max);
            if apart > 1e-6 {
                moved.push(format!("{name}, stretched {:.2}: {apart:.3} pt", was.horizontal));
            }
            let left = t.style_scale().unwrap();
            let stretch = if keeps { was.horizontal } else { 1.0 };
            assert!((left.points - 1.0).abs() < 1e-9, "{name}: the even part goes into the size");
            if (left.horizontal - stretch).abs() > 1e-9 {
                moved.push(format!("{name}, stretched {:.2}: {:.2} is left on the object", was.horizontal, left.horizontal));
            }
        }
    }
    assert!(moved.is_empty(), "{}", moved.join("\n"));

    // A run without characters draws nothing, so its rotation doesn't count.
    let mut t = point("Rotate AV", style(40.0));
    t.runs.push(TextRun::new("", turned(30.0)));
    t.xf = Affine::scale_non_uniform(2.0, 1.0);
    let before = on_page(&t);
    assert_eq!(t.try_scale_text_attributes(), Ok(true));
    assert_eq!(t.xf, Affine::IDENTITY, "nothing is left on the object");
    let after = on_page(&t);
    assert_eq!(after.len(), before.len());
    assert!(before.iter().zip(&after).all(|(a, b)| a.distance(*b) < 1e-6), "{before:?} became {after:?}");
}
