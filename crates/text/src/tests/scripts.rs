//! Superscript, subscript and synthesized small caps (Character panel, Document Setup → Type).

use kurbo::Shape;
use vectorcraft_doc::{CharPosition, CharStyle, ScriptMetrics, TextObject, TextRun};

use crate::*;

fn layout_of(text: &str, st: CharStyle) -> TextLayout {
    layout(FontDb::global(), &TextObject::point(kurbo::Point::ZERO, text, st))
}

fn glyph_box(l: &TextLayout, i: usize) -> kurbo::Rect {
    l.glyphs[i].outline.bounding_box()
}

#[test]
fn superscript_and_subscript_scale_and_shift_glyphs() {
    let base = CharStyle { size: 20.0, ..CharStyle::default() };
    let normal = layout_of("H", base.clone());
    let m = ScriptMetrics { size: 50.0, position: 40.0 };
    let sup = layout_of("H", CharStyle { position: CharPosition::Superscript(m), ..base.clone() });
    let sub = layout_of("H", CharStyle { position: CharPosition::Subscript(m), ..base.clone() });
    let (n, p, b) = (glyph_box(&normal, 0), glyph_box(&sup, 0), glyph_box(&sub, 0));
    // Half the height and advance.
    assert!((p.height() - n.height() * 0.5).abs() < 0.05, "{p:?} vs {n:?}");
    assert!((sup.glyphs[0].advance - normal.glyphs[0].advance * 0.5).abs() < 1e-6);
    // Raised / lowered by 40% of 20 pt (y points down).
    assert!((p.y1 - (n.y1 - 8.0)).abs() < 0.05, "{p:?}");
    assert!((b.y1 - (n.y1 + 8.0)).abs() < 0.05, "{b:?}");
    // Line metrics keep the full size.
    assert_eq!(sup.lines[0].ascent, normal.lines[0].ascent);
}

#[test]
fn small_caps_draw_lowercase_as_smaller_capitals() {
    let base = CharStyle { size: 20.0, ..CharStyle::default() };
    let cap = layout_of("A", base.clone());
    let cap14 = layout_of("A", CharStyle { size: 14.0, ..base.clone() });
    let small = layout_of("Aa", CharStyle { small_caps: Some(70.0), ..base.clone() });
    // The capital is unchanged; the lowercase letter is a capital A at 70% (14 pt).
    assert_eq!(small.glyphs[0].advance, cap.glyphs[0].advance);
    assert!((small.glyphs[1].advance - cap14.glyphs[0].advance).abs() < 1e-6);
    let (a, s) = (glyph_box(&cap14, 0), glyph_box(&small, 1));
    assert!((s.height() - a.height()).abs() < 0.05, "{s:?} vs {a:?}");
    // Byte offsets still map back to the source characters.
    assert_eq!((small.glyphs[1].byte, small.glyphs[1].len), (1, 1));
    // All Caps wins over Small Caps.
    let all = layout_of("a", CharStyle { all_caps: true, small_caps: Some(70.0), ..base });
    assert_eq!(all.glyphs[0].advance, cap.glyphs[0].advance);
}

/// The family of [`glyph_faces`]' font.
const SUBSET: &str = "Case Subset Test";

/// Each glyph of `text` in style `st` set in a font that has only the characters `chars`: its
/// source byte, and whether that font draws it. Every glyph is a character's own (not the glyph a
/// font shows for a character it lacks), and those of one source character are in one font.
fn glyph_faces(chars: &str, text: &str, st: &CharStyle) -> Vec<(usize, bool)> {
    let db = FontDb::with_font_dirs(vec![]);
    let outline = kurbo::Rect::new(50.0, 0.0, 450.0, 700.0).to_path(0.1);
    let glyphs: Vec<FileGlyph> = chars.chars().map(|ch| FileGlyph { ch, outline: outline.clone(), advance: 500.0 }).collect();
    let info = FileFontInfo { family: SUBSET.into(), style: "Regular".into(), ..Default::default() };
    assert_eq!(db.add_font(build_file_font(&info, &glyphs).unwrap()), 1);
    let subset = db.face(SUBSET, "Regular").unwrap().id();
    let st = CharStyle { font_family: SUBSET.into(), font_style: "Regular".into(), size: 20.0, ..st.clone() };
    let l = layout(&db, &TextObject::point(kurbo::Point::ZERO, text, st));
    assert!(l.glyphs.iter().all(|g| g.gid != 0), "{text:?} in a font of {chars:?}");
    assert!(l.glyphs.windows(2).all(|w| w[0].byte != w[1].byte || w[0].font_id == w[1].font_id), "{text:?} in a font of {chars:?}");
    l.glyphs.iter().map(|g| (g.byte, g.font_id == subset)).collect()
}

#[test]
fn all_caps_take_the_font_that_has_the_capitals() {
    let caps = CharStyle { all_caps: true, ..CharStyle::default() };
    // The font has the capital but not the letter as typed.
    assert_eq!(glyph_faces("H", "hH", &caps), [(0, true), (1, true)]);
    assert_eq!(glyph_faces("H", "he", &caps), [(0, true), (1, false)]);
    // The font has the letter as typed but not its capital.
    assert_eq!(glyph_faces("h", "hH", &caps), [(0, false), (1, false)]);
    // A character whose capital is several letters takes a font that has them all.
    assert_eq!(glyph_faces("S", "\u{df}", &caps), [(0, true), (0, true)]);
    assert_eq!(glyph_faces("\u{df}", "\u{df}", &caps), [(0, false), (0, false)]);
    assert_eq!(glyph_faces("F\u{fb01}", "\u{fb01}", &caps), [(0, false), (0, false)]);
    assert_eq!(glyph_faces("FI", "\u{fb01}", &caps), [(0, true), (0, true)]);
    // Digits take the style's numeral system, not a case.
    assert_eq!(glyph_faces("1", "1\u{661}", &CharStyle { digits: vectorcraft_doc::Digits::Arabic, ..caps }), [(0, true), (1, true)]);
}

#[test]
fn small_caps_take_the_font_that_has_the_capitals() {
    let small = CharStyle { small_caps: Some(70.0), ..CharStyle::default() };
    assert_eq!(glyph_faces("H", "hH", &small), [(0, true), (1, true)]);
    assert_eq!(glyph_faces("h", "hH", &small), [(0, false), (1, false)]);
    assert_eq!(glyph_faces("S", "\u{df}", &small), [(0, true), (0, true)]);
    assert_eq!(glyph_faces("\u{df}", "\u{df}", &small), [(0, false), (0, false)]);
    // Type with both settings on is drawn in All Caps.
    assert_eq!(glyph_faces("H", "hH", &CharStyle { all_caps: true, ..small }), [(0, true), (1, true)]);
}

#[test]
fn type_without_a_case_setting_takes_the_font_that_has_its_letters() {
    let plain = CharStyle::default();
    assert_eq!(glyph_faces("H", "hH", &plain), [(0, false), (1, true)]);
    assert_eq!(glyph_faces("h", "hH", &plain), [(0, true), (1, false)]);
    assert_eq!(glyph_faces("S", "\u{df}", &plain), [(0, false)]);
    assert_eq!(glyph_faces("\u{df}", "\u{df}", &plain), [(0, true)]);
}

#[test]
fn cased_chars_are_the_characters_drawn() {
    let drawn = |text: &str, st: &CharStyle| cased_chars(text, st).collect::<String>();
    let plain = CharStyle::default();
    let caps = CharStyle { all_caps: true, ..plain.clone() };
    let small = CharStyle { small_caps: Some(70.0), ..plain.clone() };
    for (text, as_typed, in_caps, in_small_caps) in [
        ("hH1 \n", "hH1 ", "HH1 ", "HH1 "),
        ("\u{df}", "\u{df}", "SS", "SS"),
        // A mark goes with its letter. The titlecase Dž is not a lowercase letter.
        ("e\u{301}", "e\u{301}", "E\u{301}", "E\u{301}"),
        ("\u{1c5}", "\u{1c5}", "\u{1c4}", "\u{1c5}"),
        ("H\u{345}", "H\u{345}", "H\u{399}", "H\u{345}"),
    ] {
        assert_eq!(
            (drawn(text, &plain), drawn(text, &caps), drawn(text, &small)),
            (as_typed.into(), in_caps.into(), in_small_caps.into()),
            "{text:?}"
        );
    }
    let hindi = CharStyle { digits: vectorcraft_doc::Digits::Hindi, ..caps };
    assert_eq!(drawn("a1", &hindi), "A\u{661}");
}

/// A mark in a run of another color is part of its letter's cluster, so it is drawn in the letter's
/// case; in a run that is shaped apart, it is a cluster of its own, drawn as typed in Small Caps.
#[test]
fn a_mark_in_the_next_run_is_drawn_in_its_letters_case() {
    let mut t = TextObject::point(Point::ZERO, "H\u{345}h\u{345}", CharStyle { small_caps: Some(70.0), ..Default::default() });
    let whole = t.runs[0].clone();
    let run = |text: &str, st: CharStyle| TextRun { text: text.into(), style: st, ..whole.clone() };
    assert_eq!(drawn_clusters(&t.runs), [(2, false), (2, true)]);
    let unfilled = CharStyle { fill: vectorcraft_doc::color::Paint::None, ..whole.style.clone() };
    t.runs = vec![run("H", whole.style.clone()), run("\u{345}h\u{345}", unfilled)];
    assert_eq!(shaped_texts(&t.runs).iter().map(|(_, text)| text.as_ref()).collect::<Vec<_>>(), ["H\u{345}h\u{345}"]);
    assert_eq!(drawn_clusters(&t.runs), [(2, false), (2, true)]);
    // A mark with tracking that drops standard ligatures is drawn in its letter's case as well: it
    // takes the glyph it has without the tracking.
    let glyph_ids = |t: &TextObject| layout(FontDb::global(), t).glyphs.iter().map(|g| g.gid).collect::<Vec<_>>();
    t.runs = vec![run("h\u{345}", whole.style.clone())];
    let untracked = glyph_ids(&t);
    let tracked = CharStyle { tracking: LIGATURE_TRACKING_LIMITS.1 + 1.0, ..whole.style.clone() };
    t.runs = vec![run("h", whole.style.clone()), run("\u{345}", tracked)];
    assert_eq!(shaped_texts(&t.runs).iter().map(|(_, text)| text.as_ref()).collect::<Vec<_>>(), ["h\u{345}"]);
    assert_eq!(drawn_clusters(&t.runs), [(2, true)]);
    assert_eq!(glyph_ids(&t), untracked);
    let larger = CharStyle { size: 99.0, ..whole.style.clone() };
    t.runs = vec![run("h", whole.style.clone()), run("\u{345}", larger)];
    assert_eq!(shaped_texts(&t.runs).len(), 2);
    assert_eq!(drawn_clusters(&t.runs), [(1, true), (1, false)]);
}

/// A glyph takes the tracking of one run, so a mark with tracking of its own is a cluster apart from
/// its letter, whether or not the tracking drops standard ligatures.
#[test]
fn a_mark_with_its_own_tracking_is_a_cluster_apart_from_its_letter() {
    let plain = CharStyle { size: 20.0, ..CharStyle::default() };
    // Each glyph's source byte and length, with `tracking` on the mark.
    let clusters = |tracking: f64| {
        let mut t = TextObject::point(Point::ZERO, "q", plain.clone());
        t.runs.push(TextRun { text: "\u{301}".into(), style: CharStyle { tracking, ..plain.clone() }, ..t.runs[0].clone() });
        layout(FontDb::global(), &t).glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>()
    };
    assert_eq!(clusters(plain.tracking), [(0, 3), (0, 3)], "the bundled font sets the acute as a glyph of its own");
    let (tight, loose) = LIGATURE_TRACKING_LIMITS;
    for tracking in [tight - 1.0, 10.0, loose + 1.0] {
        assert_eq!(clusters(tracking), [(0, 1), (1, 2)], "tracking {tracking} on the mark");
    }
}
