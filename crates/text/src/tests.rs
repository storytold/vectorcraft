use super::*;
use craft_geom::PathData;
use kurbo::{Affine, Shape};
use vectorcraft_doc::{CharStyle, Justify, OpticalSpacing, TextKind, TextRun};

mod aki;
mod alternates;
mod axes;
mod bidi;
mod bitmaps;
mod by_run;
mod char_list;
mod colr;
mod combos;
mod composed_accents;
mod composers;
mod composite;
mod devanagari;
mod embed;
mod fit;
mod glyph_alternates;
mod hang;
mod harakat;
mod hyphen_face;
mod inline;
mod joiners;
mod justify;
mod kept_layouts;
mod kern_order;
mod kerning_before;
mod ligature_carets;
mod mac_fonts;
mod output_layouts;
mod packed;
mod path_effects;
mod path_joins;
mod recently_added;
pub(crate) mod regular_style;
mod restyle;
mod ruby;
mod scale_attributes;
mod scripts;
mod shape_plans;
mod similar;
mod snap;
pub(crate) mod svg_glyphs;
pub(crate) mod sysfonts;
mod table_order;
mod tsume;
mod typo;
mod variable;
mod versions;
mod vertical;
mod vietnamese;
mod warichu;
mod whole_widths;

/// The folder of the bundled font files. Cargo and nextest name the folder of the crate when they start a test.
/// The one that `env!` compiled in does not exist where a test archive of another machine runs.
pub(crate) fn font_dir() -> std::path::PathBuf {
    let krate = std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into());
    std::path::Path::new(&krate).join("../../assets/fonts")
}

/// The bundled fonts only: what these tests measure doesn't change with the fonts installed.
fn db() -> &'static FontDb {
    static DB: std::sync::OnceLock<FontDb> = std::sync::OnceLock::new();
    DB.get_or_init(|| FontDb::with_font_dirs(vec![]))
}

fn style(size: f64) -> CharStyle {
    CharStyle { size, ..CharStyle::default() }
}

fn serif(size: f64) -> CharStyle {
    CharStyle { font_family: "Source Serif 4".into(), ..style(size) }
}

fn point(text: &str, st: CharStyle) -> TextObject {
    TextObject::point(Point::ZERO, text, st)
}

fn area(text: &str, st: CharStyle, frame: Rect, justify: Justify) -> TextObject {
    let mut t = point(text, st);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&frame.to_path(0.1)) };
    t.xf = Affine::IDENTITY;
    t.para.justify = justify;
    t
}

fn width(t: &TextObject) -> f64 {
    let l = layout(db(), t);
    l.glyphs.iter().map(|g| g.advance).sum()
}

const LOREM: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.";

#[test]
fn bundled_families_and_styles() {
    let f = db().families();
    for fam in ["Source Sans 3", "Source Serif 4", "Inter", "JetBrains Mono"] {
        assert!(f.iter().any(|x| x == fam), "{fam} missing from {f:?}");
    }
    let s = db().styles("Source Sans 3");
    assert_eq!(s.first().map(String::as_str), Some("Regular"), "{s:?}");
    assert!(s.iter().any(|x| x == "Bold") && s.iter().any(|x| x == "Italic") && s.iter().any(|x| x == "Semibold"), "{s:?}");
}

#[test]
fn style_lookup_and_fallback() {
    let f = db().face("Inter", "Semibold").unwrap();
    assert_eq!((f.family.as_str(), f.style.as_str()), ("Inter", "SemiBold"));
    let f = db().face("inter", "Bold").unwrap();
    assert_eq!(f.style, "SemiBold", "closest weight");
    let f = db().face("No Such Font", "Regular").unwrap();
    assert_eq!((f.family.as_str(), f.style.as_str()), ("Source Sans 3", "Regular"));
    let f = db().face("No Such Font", "Bold").unwrap();
    assert_eq!(f.style, "Bold");
    assert_eq!(db().face("Source Sans 3", "Italic").unwrap().style, "Italic");
}

#[test]
fn add_font_rejects_garbage_and_duplicates() {
    assert_eq!(db().add_font(vec![1, 2, 3]), 0);
    let bytes = include_bytes!("../../../assets/fonts/Inter-Regular.ttf").to_vec();
    assert_eq!(db().add_font(bytes), 0, "already bundled");
}

/// Character panel menu › System Layout: each character that takes space advances by a whole
/// number of points, at least one. Off (the default) keeps the font's fractional advances. A
/// tate-chu-yoko continuation stays at zero.
/// <https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/turn-fractional-character-widths-off-or-on.html>
#[test]
fn system_layout_rounds_positive_advances_to_whole_points() {
    let mut off = point("Hi", style(13.0));
    off.runs[0].style.tracking = 50.0;
    assert!(!off.system_layout);
    let fractional: Vec<f64> = layout(db(), &off).glyphs.iter().map(|g| g.advance).collect();
    assert!(fractional.iter().any(|a| (a - a.round()).abs() > 1e-6), "{fractional:?}");
    let mut on = off.clone();
    on.system_layout = true;
    let whole: Vec<f64> = layout(db(), &on).glyphs.iter().map(|g| g.advance).collect();
    assert!(whole.iter().all(|a| *a >= 1.0 && (a - a.round()).abs() < 1e-9), "{whole:?}");
    assert!(fractional.iter().zip(&whole).any(|(a, b)| (a - b).abs() > 0.05), "{fractional:?} {whole:?}");
    let mut tiny = point("i", style(0.4));
    tiny.system_layout = true;
    let laid = layout(db(), &tiny);
    assert!(laid.glyphs.iter().any(|g| (g.advance - 1.0).abs() < 1e-9), "{:?}", laid.glyphs.iter().map(|g| g.advance).collect::<Vec<_>>());
    let mut tcy = point("10", style(20.0));
    tcy.vertical = true;
    tcy.system_layout = true;
    let adv: Vec<f64> = layout(db(), &tcy).glyphs.iter().map(|g| g.advance).collect();
    assert!(adv.contains(&0.0), "a tate-chu-yoko continuation stays at zero: {adv:?}");
    assert!(adv.iter().all(|a| *a == 0.0 || (a - a.round()).abs() < 1e-9), "{adv:?}");
}

/// Character panel menu › Fractional Widths, off: each character that takes space advances by a
/// whole number of points, at least one. On (the default) keeps the font's fractional advances,
/// including tracking. A tate-chu-yoko continuation stays at zero.
/// <https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/turn-fractional-character-widths-off-or-on.html>
#[test]
fn fractional_widths_off_rounds_positive_advances_to_whole_points() {
    let mut on = point("Hi", style(13.0));
    on.runs[0].style.tracking = 50.0;
    assert!(on.fractional_widths);
    let fractional: Vec<f64> = layout(db(), &on).glyphs.iter().map(|g| g.advance).collect();
    assert!(fractional.iter().any(|a| (a - a.round()).abs() > 1e-6), "{fractional:?}");
    let mut off = on.clone();
    off.fractional_widths = false;
    let whole: Vec<f64> = layout(db(), &off).glyphs.iter().map(|g| g.advance).collect();
    assert!(whole.iter().all(|a| *a >= 1.0 && (a - a.round()).abs() < 1e-9), "{whole:?}");
    assert!(fractional.iter().zip(&whole).any(|(a, b)| (a - b).abs() > 0.05), "{fractional:?} {whole:?}");
    // Smaller than half a point: rounding alone would be 0, which would run the type together.
    let mut tiny = point("i", style(0.4));
    tiny.fractional_widths = false;
    let laid = layout(db(), &tiny);
    assert!(laid.glyphs.iter().any(|g| (g.advance - 1.0).abs() < 1e-9), "{:?}", laid.glyphs.iter().map(|g| g.advance).collect::<Vec<_>>());
    let mut tcy = point("10", style(20.0));
    tcy.vertical = true;
    tcy.fractional_widths = false;
    let adv: Vec<f64> = layout(db(), &tcy).glyphs.iter().map(|g| g.advance).collect();
    assert!(adv.contains(&0.0), "a tate-chu-yoko continuation stays at zero: {adv:?}");
    assert!(adv.iter().all(|a| *a == 0.0 || (a - a.round()).abs() < 1e-9), "{adv:?}");
}

#[test]
fn glyph_count_and_advances() {
    let l = layout(db(), &point("Hello", style(24.0)));
    assert_eq!(l.glyphs.len(), 5);
    assert_eq!(l.lines.len(), 1);
    for (i, g) in l.glyphs.iter().enumerate() {
        assert!(g.advance > 0.0);
        assert_eq!(g.byte, i);
        assert!(!g.outline.elements().is_empty());
    }
    // Glyphs sit on the baseline (y = 0), ascenders above it (y < 0, y-down).
    let h = l.glyphs[0].outline.bounding_box();
    assert!(h.y0 < -10.0 && h.y1.abs() < 1.0, "{h:?}");
    assert!(l.bounds.width() > 30.0);
}

#[test]
fn ligatures_and_kerning() {
    // "fi" forms a ligature in Source Serif 4: one glyph covering two bytes.
    let l = layout(db(), &point("fi", serif(20.0)));
    assert_eq!(l.glyphs.len(), 1);
    assert_eq!(l.glyphs[0].len, 2);
    // Metrics kerning tightens "AV"; manual kerning 0 disables it.
    let auto = width(&point("AV", style(100.0)));
    let off = width(&point("AV", CharStyle { kerning: Some(0.0), ..style(100.0) }));
    assert!(auto < off - 1.0, "auto {auto} off {off}");
}

#[test]
fn point_text_lines_and_auto_leading() {
    let l = layout(db(), &point("one\ntwo\n", style(10.0)));
    assert_eq!(l.lines.len(), 3);
    assert_eq!(l.lines[0].baseline, 0.0);
    assert!((l.lines[1].baseline - 12.0).abs() < 1e-9);
    assert!((l.lines[2].baseline - 24.0).abs() < 1e-9);
    assert_eq!((l.lines[0].start, l.lines[0].end), (0, 3));
    assert_eq!((l.lines[1].start, l.lines[1].end), (4, 7));
    assert_eq!((l.lines[2].start, l.lines[2].end), (8, 8));
}

#[test]
fn explicit_leading() {
    let l = layout(db(), &point("a\nb", CharStyle { leading: Some(30.0), ..style(10.0) }));
    assert!((l.lines[1].baseline - 30.0).abs() < 1e-9);
}

#[test]
fn point_alignment() {
    let mut t = point("Centered", style(20.0));
    let w = width(&t);
    t.para.justify = Justify::Center;
    let l = layout(db(), &t);
    assert!((l.lines[0].x0 + w / 2.0).abs() < 1e-6 && (l.lines[0].x1 - w / 2.0).abs() < 1e-6);
    t.para.justify = Justify::Right;
    let l = layout(db(), &t);
    assert!(l.lines[0].x1.abs() < 1e-6);
    assert!(l.glyphs[0].origin.x < -w + 1e-6);
}

#[test]
fn tracking_and_scale() {
    let base = width(&point("abcd", style(10.0)));
    let tracked = width(&point("abcd", CharStyle { tracking: 100.0, ..style(10.0) }));
    assert!((tracked - base - 4.0 * 1.0).abs() < 1e-6, "{base} {tracked}");
    let wide = width(&point("abcd", CharStyle { h_scale: 200.0, ..style(10.0) }));
    assert!((wide - 2.0 * base).abs() < 0.05);
    let l = layout(db(), &point("x", CharStyle { baseline_shift: 5.0, ..style(10.0) }));
    let b = l.glyphs[0].outline.bounding_box();
    assert!(b.y1 < -4.0, "shifted up: {b:?}");
}

/// In horizontally scaled type, tracking and manual kerning are thousandths of the em as the scale
/// draws it (`spacing_scale`): at 50% they add half the space they add at 100%, after every
/// character, as the page of users' `.ai` files spaces such type.
#[test]
fn tracking_and_manual_kerning_take_the_horizontal_scale() {
    let laid =
        |h_scale: f64, tracking: f64, kerning: Option<f64>| layout(db(), &point("Wave", CharStyle { h_scale, tracking, kerning, ..style(20.0) }));
    let advances = |l: &TextLayout| l.glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    let line = |l: &TextLayout| l.lines[0].x1 - l.lines[0].x0;
    // 200/1000 of a 20 pt em: 4 pt after each character at 100%, 2 pt at 50%.
    for (h_scale, extra) in [(100.0, 4.0), (50.0, 2.0)] {
        for (name, plain, spaced) in [
            ("tracking", laid(h_scale, 0.0, None), laid(h_scale, 200.0, None)),
            ("manual kerning", laid(h_scale, 0.0, Some(0.0)), laid(h_scale, 0.0, Some(200.0))),
        ] {
            let (a, b) = (advances(&plain), advances(&spaced));
            assert_eq!(a.len(), 4, "{name}: {a:?}");
            assert_eq!(a.len(), b.len(), "{name}");
            for (p, s) in a.iter().zip(&b) {
                assert!((s - p - extra).abs() < 1e-9, "{name} at {h_scale}%: {extra} pt more after each character: {a:?} {b:?}");
            }
            let longer = line(&spaced) - line(&plain);
            assert!((longer - 4.0 * extra).abs() < 1e-9, "{name} at {h_scale}%: the line is {} pt longer, not {longer}", 4.0 * extra);
        }
    }
}

/// A centred or right-aligned line is as wide as its characters without the tracking after the
/// last one, as the page of users' `.ai` files aligns tracked lines: centred half that tracking
/// right of a line measured with it, right-aligned the whole tracking right, so the last glyph's
/// own advance ends on the anchor or the frame's edge. The tracking is still in the last glyph's
/// advance (the caret after it, and a selection of it, keep it).
#[test]
fn an_aligned_line_leaves_its_last_characters_tracking_out_of_its_width() {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    // 200/1000 of a 20 pt em: 4 pt after each character, also at 50% Horizontal Scale with 400.
    for (tracking, h_scale, after) in [(200.0, 100.0, 4.0), (-100.0, 100.0, -2.0), (400.0, 50.0, 4.0)] {
        let st = CharStyle { tracking, h_scale, ..style(20.0) };
        let mut t = point("Wave", st.clone());
        let w = width(&t);
        let start = |t: &TextObject| layout(db(), t).glyphs[0].origin.x;
        let end = |t: &TextObject| {
            let l = layout(db(), t);
            let last = l.glyphs.last().unwrap();
            last.origin.x + last.advance
        };
        assert!(near(start(&t), 0.0), "left aligned point type starts at its anchor");
        t.para.justify = Justify::Center;
        assert!(near(start(&t), -(w - after) / 2.0), "{tracking} at {h_scale}%: centred from {}, not {}", -(w - after) / 2.0, start(&t));
        t.para.justify = Justify::Right;
        assert!(near(end(&t) - after, 0.0), "{tracking} at {h_scale}%: right aligned, the last glyph ends {} past the anchor", end(&t) - after);
        let plain = layout(db(), &TextObject { runs: vec![TextRun::new("Wave", CharStyle { tracking: 0.0, ..st.clone() })], ..t.clone() });
        let tracked = layout(db(), &t);
        let last_advance = |l: &TextLayout| l.glyphs.last().unwrap().advance;
        assert!(near(last_advance(&tracked) - last_advance(&plain), after), "{tracking}: the last glyph keeps its tracking");
        // Area type: the same in its frame.
        let frame = Rect::new(0.0, 0.0, 300.0, 100.0);
        let centred = area("Wave", st.clone(), frame, Justify::Center);
        assert!(near(start(&centred), (300.0 - (w - after)) / 2.0), "{tracking}: centred area type starts at {}", start(&centred));
        let right = area("Wave", st.clone(), frame, Justify::Right);
        assert!(near(end(&right) - after, 300.0), "{tracking}: right aligned area type ends {} past its edge", end(&right) - after - 300.0);
        // A line that ends in a space keeps its last letter's tracking: the space comes after it,
        // and only the space's own tracking hangs past the edge.
        let spaced = area("Wave ", st, frame, Justify::Right);
        let l = layout(db(), &spaced);
        let space = l.glyphs.iter().find(|g| g.byte == 4).unwrap();
        assert!(
            near(space.origin.x + space.advance - after, 300.0),
            "{tracking}: the space ends {} past the edge",
            space.origin.x + space.advance - after - 300.0
        );
    }
}

/// Spaces typed before a paragraph's end or a forced line break count in an aligned line's width,
/// all but the tracking after the last one, as the page of users' `.ai` files sets them: a centred
/// line is centred with them and a right-aligned line ends them on its anchor.
#[test]
fn an_aligned_line_counts_the_spaces_typed_at_its_end() {
    // 200/1000 of a 20 pt em.
    let (st, after) = (CharStyle { tracking: 200.0, ..style(20.0) }, 4.0);
    let aligned = |text: &str, justify: Justify| {
        let mut o = point(text, st.clone());
        o.para.justify = justify;
        layout(db(), &o)
    };
    let bare = aligned("Zorbin", Justify::Center).glyphs[0].origin.x;
    for (text, ending) in [("Zorbin  ", "a paragraph's end"), ("Zorbin  \u{2028}Zorbin", "a forced line break")] {
        let lay = aligned(text, Justify::Center);
        // The first line's glyphs up to its last space, each with its tracking.
        let width: f64 = lay.glyphs.iter().filter(|g| g.line == 0 && g.byte < 8).map(|g| g.advance).sum::<f64>() - after;
        let start = lay.glyphs[0].origin.x;
        assert!(start < bare, "{ending}: the spaces move the line left of {bare}, to {start}");
        assert!((start + width / 2.0).abs() < 1e-6, "{ending}: centred from {start}, not {}", -width / 2.0);
        let lay = aligned(text, Justify::Right);
        let last = lay.glyphs.iter().find(|g| g.byte == 7).unwrap();
        let end = last.origin.x + last.advance - after;
        assert!(end.abs() < 1e-6, "{ending}: right aligned, the spaces end {end} from the anchor");
    }
    // Desired word spacing scales a space's tracking with its advance: the tracking left out is
    // the scaled one.
    let mut spaced = point("Zorbin  ", st.clone());
    spaced.para.justify = Justify::Right;
    spaced.para.justification.word_spacing = [0.0, 50.0, 100.0];
    let lay = layout(db(), &spaced);
    let last = lay.glyphs.iter().find(|g| g.byte == 7).unwrap();
    let end = last.origin.x + last.advance - after * 0.5;
    assert!(end.abs() < 1e-6, "at 50% Desired word spacing the spaces end {end} from the anchor");
    // In area type they count only as far as the frame has room: more spaces than fit take the
    // line to the frame's left edge, not past it.
    let frame = Rect::new(0.0, 0.0, 120.0, 100.0);
    let lay = layout(db(), &area(&format!("Zorbin{}", " ".repeat(40)), st, frame, Justify::Right));
    assert_eq!(lay.lines.len(), 1, "the spaces don't wrap");
    assert!(lay.glyphs[0].origin.x.abs() < 1e-6, "the line starts {} from the frame's left edge", lay.glyphs[0].origin.x);
}

/// Right-aligned area type with a tab sets the text after its last tab as it sets a right-aligned
/// line: the last glyph's advance, less the tracking after it, ends on the frame's edge.
#[test]
fn the_text_after_the_last_tab_of_right_aligned_type_leaves_its_last_tracking_out() {
    let frame = Rect::new(0.0, 0.0, 336.0, 100.0);
    let lay = layout(db(), &area("Item\t24.00", CharStyle { tracking: 200.0, ..style(13.0) }, frame, Justify::Right));
    assert!(lay.glyphs[0].origin.x.abs() < 1e-6, "the item starts at the left edge: {}", lay.glyphs[0].origin.x);
    let last = lay.glyphs.last().unwrap();
    let after = 200.0 / 1000.0 * 13.0;
    let end = last.origin.x + last.advance - after;
    assert!((end - 336.0).abs() < 1e-6, "the price ends at {end}, not on the edge");
}

/// Which lines leave the tracking after their last character out of their width
/// (`LineInfo::trailing`): those a paragraph's end, a forced line break or a wrap ends, also a
/// wrap at a space (the space hangs past the line). Spaces typed before a paragraph's end or a
/// forced line break end the line themselves, and the letter before them keeps its tracking; they
/// count in the width, less the last one's tracking (negative `trailing`), but not a tab. The
/// tracking stays in a line a hyphen ends, one whose last character hangs (burasagari, Optical Margin
/// Alignment), a justified line, right-to-left lines and lines ending in a right-to-left run,
/// vertical type and type on a path.
#[test]
fn which_lines_leave_the_tracking_after_their_last_character_out() {
    let st = CharStyle { tracking: 200.0, ..style(20.0) };
    // 200/1000 of a 20 pt em.
    let t = 4.0;
    let trailing = |o: &TextObject| layout(db(), o).lines.iter().map(|l| l.trailing).collect::<Vec<_>>();
    let centred = |text: &str| {
        let mut o = point(text, st.clone());
        o.para.justify = Justify::Center;
        o
    };
    let narrow = Rect::new(0.0, 0.0, 90.0, 300.0);
    assert_eq!(trailing(&area("Wave Wave", st.clone(), narrow, Justify::Center)), [t, t], "a wrap at a space");
    assert_eq!(trailing(&area("Wave-Wave", st.clone(), narrow, Justify::Center)), [t, t], "a wrap after a hyphen");
    assert_eq!(trailing(&centred("Wave\u{2028}Wave")), [t, t], "a forced line break");
    // A space typed at the end counts, all but its tracking: the alignment ends past `x1`.
    let space = layout(db(), &centred("Wave ")).glyphs[4].advance - t;
    assert_eq!(trailing(&centred("Wave \u{2028}Wave")), [-space, t], "a space typed before a forced line break");
    assert_eq!(trailing(&centred("Wave \nWave")), [-space, t], "a space typed before a paragraph's end");
    assert_eq!(trailing(&centred("Wave\t\nWave")), [0.0, t], "a tab typed before a paragraph's end");
    assert_eq!(trailing(&centred("Wave \t\nWave")), [0.0, t], "a space and a tab typed before a paragraph's end");
    // Hyphenated: the hyphen ends the line, and has no tracking.
    let mut hyphenated = area("internationalization", st.clone(), Rect::new(0.0, 0.0, 120.0, 300.0), Justify::Right);
    hyphenated.para.hyphenate = true;
    hyphenated.para.composer = vectorcraft_doc::Composer::SingleLine;
    let lay = layout(db(), &hyphenated);
    assert!(lay.lines.len() > 1 && lay.lines[0].end < "internationalization".len(), "the word is hyphenated: {:?}", lay.lines);
    assert_eq!(lay.lines[0].trailing, 0.0, "a hyphenated line");
    // Justified: justification counts it (only the paragraph's last line is aligned).
    assert_eq!(trailing(&area("Wave Wave", st.clone(), narrow, Justify::JustifyLeft)), [0.0, t], "a justified line");
    // A last character that hangs.
    let mut hanging = area("あいう。", st.clone(), Rect::new(0.0, 0.0, 300.0, 100.0), Justify::Center);
    hanging.para.burasagari = vectorcraft_doc::Burasagari::Forced;
    assert_eq!(trailing(&hanging), [0.0], "a full stop burasagari hangs");
    let mut optical = area("Wave.", st.clone(), Rect::new(0.0, 0.0, 300.0, 100.0), Justify::Right);
    optical.optical_margin = true;
    assert_eq!(trailing(&optical), [0.0], "a full stop Optical Margin Alignment hangs");
    optical.runs = vec![TextRun::new("Wave", st.clone())];
    assert_eq!(trailing(&optical), [t], "a letter that doesn't hang");
    // Right to left: a right-to-left paragraph ending in Latin, a Latin one ending in Hebrew.
    assert_eq!(trailing(&centred("שלום abc")), [0.0], "a right-to-left paragraph");
    assert_eq!(trailing(&centred("abc שלום")), [0.0], "a right-to-left run ending the line");
    // Vertical type.
    let mut vertical = centred("Wave");
    vertical.vertical = true;
    assert_eq!(trailing(&vertical), [0.0], "vertical type");
    // Type on a path: its line runs along the path, and its alignment leaves the tracking out
    // along it (`a_line_on_a_path_leaves_its_last_characters_tracking_out`).
    let mut on_path = centred("Wave");
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(500.0)), start: 0.0, end: None };
    assert_eq!(trailing(&on_path), [0.0], "type on a path");
}

/// A straight path `len` long, left to right along y = 50.
fn straight_path(len: f64) -> kurbo::BezPath {
    let mut line = kurbo::BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((len, 50.0));
    line
}

/// Centred and right-aligned type on a path is aligned along the path without the tracking after
/// its last character, as point type is: the page of users' `.ai` files centres tracked path type
/// so. The tracking stays in the last glyph's advance, a line that ends in a space keeps it, and
/// what fits on the path is as before.
#[test]
fn a_line_on_a_path_leaves_its_last_characters_tracking_out() {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    // 200/1000 of a 20 pt em.
    let (st, after) = (CharStyle { tracking: 200.0, ..style(20.0) }, 4.0);
    let on_path = |text: &str, len: f64, justify: Justify| {
        let mut o = point(text, st.clone());
        o.para.justify = justify;
        o.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(len)), start: 0.0, end: None };
        layout(db(), &o)
    };
    let end = |l: &TextLayout| {
        let last = l.glyphs.last().unwrap();
        last.origin.x + last.advance
    };
    let w = width(&point("Wave", st.clone()));
    assert!(near(on_path("Wave", 500.0, Justify::Left).glyphs[0].origin.x, 0.0), "left aligned, it starts at the path's start");
    let centred = on_path("Wave", 500.0, Justify::Center);
    assert!(
        near(centred.glyphs[0].origin.x, (500.0 - (w - after)) / 2.0),
        "centred from {}, not {}",
        centred.glyphs[0].origin.x,
        (500.0 - (w - after)) / 2.0
    );
    assert!(near(end(&centred) - centred.glyphs[0].origin.x, w), "the last glyph keeps its tracking");
    let right = on_path("Wave", 500.0, Justify::Right);
    assert!(near(end(&right) - after, 500.0), "right aligned, the last glyph ends {} past the path's end", end(&right) - after - 500.0);
    // A line that ends in a space is aligned with all its advances.
    let spaced = on_path("Wave ", 500.0, Justify::Center);
    assert!(
        near(spaced.glyphs[0].origin.x, (500.0 - width(&point("Wave ", st.clone()))) / 2.0),
        "before a space, centred from {}",
        spaced.glyphs[0].origin.x
    );
    // A path just as long as the line holds all of it, centred or right aligned; one shorter, by
    // less than that tracking, doesn't.
    for justify in [Justify::Center, Justify::Right] {
        let fits = on_path("Wave", w, justify);
        assert!(!fits.overflow && fits.glyphs.len() == 4, "{justify:?}: a path as long as the line holds it");
        let short = on_path("Wave", w - after / 2.0, justify);
        assert!(short.overflow && short.glyphs.len() == 3, "{justify:?}: a path shorter than the line doesn't hold it");
        assert!(near(short.glyphs[0].origin.x, 0.0), "{justify:?}: what fits starts at the path's start, not {}", short.glyphs[0].origin.x);
    }
    let plain = style(20.0);
    // A last character whose tracking takes its advance to nothing still leaves the tracking out.
    let w = width(&point("W", plain.clone()));
    let mut o = point("WaveW", plain.clone());
    o.runs = vec![TextRun::new("Wave", plain.clone()), TextRun::new("W", CharStyle { tracking: -w / 20.0 * 1000.0, ..plain.clone() })];
    o.para.justify = Justify::Center;
    let total = width(&o);
    o.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(500.0)), start: 0.0, end: None };
    let lay = layout(db(), &o);
    assert!(lay.glyphs[4].advance.abs() < 1e-9, "the last W takes {}", lay.glyphs[4].advance);
    let start = lay.glyphs[0].origin.x;
    assert!(near(start, (500.0 - (total + w)) / 2.0), "centred from {start}, not {}", (500.0 - (total + w)) / 2.0);
}

/// On an open path a centred or right-aligned line moves no further than keeps the middle of every
/// glyph's step on the path, at its end and at its start, unless the text starts before the path.
#[test]
fn a_line_on_an_open_path_keeps_every_glyph_on_it() {
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    // On an open path the last glyph stays on it, even with more tracking than its width.
    let wide = CharStyle { tracking: 2000.0, ..style(20.0) };
    let mut o = point("Wil", wide.clone());
    o.para.justify = Justify::Right;
    let w = width(&point("Wil", wide));
    o.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(w + 50.0)), start: 0.0, end: None };
    let lay = layout(db(), &o);
    let (l, prev) = (&lay.glyphs[2], &lay.glyphs[1]);
    assert!(l.origin.x > prev.origin.x + prev.advance - 1e-6, "the l starts {} after the i's step", l.origin.x - prev.origin.x - prev.advance);
    assert!(
        l.origin.x + l.advance / 2.0 <= w + 50.0 + 1e-6,
        "the l's step is centred {} past the path's end",
        l.origin.x + l.advance / 2.0 - w - 50.0
    );
    // A step that goes back leaves an earlier glyph's middle farthest along: the line moves no
    // further than keeps it on the path, and every glyph follows on from the one before.
    let (plain, back, on) = (style(20.0), CharStyle { tracking: -1500.0, ..style(20.0) }, CharStyle { tracking: 1500.0, ..style(20.0) });
    let mut o = point("Wiii", plain.clone());
    o.runs = vec![TextRun::new("Wi", plain.clone()), TextRun::new("i", back), TextRun::new("i", on)];
    o.para.justify = Justify::Right;
    o.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(300.0)), start: 0.0, end: None };
    let lay = layout(db(), &o);
    assert!(!lay.overflow && lay.glyphs.len() == 4, "the path holds the line");
    let second = lay.glyphs[1].origin.x + lay.glyphs[1].advance / 2.0;
    assert!(second > lay.glyphs[3].origin.x + lay.glyphs[3].advance / 2.0, "the second glyph's middle is farther along than the last's");
    assert!(near(second, 300.0), "the line moves until the second glyph's middle is at the path's end, not {second}");
    for (a, b) in lay.glyphs.iter().zip(&lay.glyphs[1..]) {
        assert!(near(b.origin.x, a.origin.x + a.advance), "a glyph starts {} from where the one before ends", b.origin.x - a.origin.x - a.advance);
    }
    // Negative tracking after the last character moves the line back: no further than keeps the
    // nearest step's middle on the path, here the first's, whose step goes back.
    let mut o = point("iWW", plain.clone());
    o.runs = vec![
        TextRun::new("i", CharStyle { tracking: -1000.0, ..plain.clone() }),
        TextRun::new("W", plain.clone()),
        TextRun::new("W", CharStyle { tracking: -200.0, ..plain.clone() }),
    ];
    o.para.justify = Justify::Right;
    let total = width(&o);
    o.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(total + 9.0)), start: 0.0, end: None };
    let lay = layout(db(), &o);
    assert!(!lay.overflow && lay.glyphs.len() == 3 && lay.glyphs[0].advance < 0.0, "the path holds the line, its first step going back");
    for (a, b) in lay.glyphs.iter().zip(&lay.glyphs[1..]) {
        assert!(near(b.origin.x, a.origin.x + a.advance), "a glyph starts {} from where the one before ends", b.origin.x - a.origin.x - a.advance);
    }
    // The first glyph's middle at the path's start: the second glyph starts half its step before.
    let second = lay.glyphs[1].origin.x;
    assert!(
        near(second, lay.glyphs[0].advance / 2.0),
        "the line moves back until the first glyph's middle is at the path's start: the second starts at {second}"
    );
    // Text that starts before an open path hides the glyphs before it: no limit there.
    let mut o = point("WWWWWWWW", plain.clone());
    o.runs = vec![TextRun::new("WWWWWWW", plain.clone()), TextRun::new("W", CharStyle { tracking: -200.0, ..plain.clone() })];
    o.para.justify = Justify::Right;
    o.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(100.0)), start: -0.5, end: None };
    let lay = layout(db(), &o);
    assert!(lay.glyphs[0].origin.x + lay.glyphs[0].advance / 2.0 <= 0.0, "the first glyph's middle is before the path's start");
    let last = lay.glyphs.last().unwrap();
    assert!(
        near(last.origin.x + last.advance + 4.0, 100.0),
        "right aligned, the last glyph ends {} from the path's end",
        last.origin.x + last.advance + 4.0 - 100.0
    );
}

/// Right-aligned type on a path that overflows is placed with the tracking after its last character
/// counted, also when right-to-left text after it makes the line keep the start of its text.
#[test]
fn overflowing_type_on_a_path_counts_its_last_tracking() {
    // 200/1000 of a 20 pt em after each letter.
    let st = CharStyle { tracking: 200.0, ..style(20.0) };
    let w = width(&point("WW", st.clone()));
    let mut o = point("WWW\u{5d0}", st);
    o.para.justify = Justify::Right;
    o.kind = TextKind::OnPath { path: PathData::from_bezpath(&straight_path(w + 1.0)), start: 0.0, end: None };
    let lay = layout(db(), &o);
    assert!(lay.overflow && lay.glyphs.len() == 2 && lay.glyphs.iter().all(|g| g.byte < 2), "the first two W fit: {:?}", lay.lines);
    let last = &lay.glyphs[1];
    let end = last.origin.x + last.advance;
    assert!((end - (w + 1.0)).abs() < 1e-6, "with its tracking, the second W ends {} from the path's end", end - w - 1.0);
}

/// With Spacing, type on a path is spaced from where the line starts: where it starts without the
/// tracking after its last character when it fits, and with it when it doesn't.
#[test]
fn a_line_on_a_path_with_spacing_is_spaced_from_where_it_starts() {
    let plain = style(20.0);
    // With Spacing on an open path that bends near its end, the glyphs are spaced from where the
    // line starts: right aligned, they sit as left-aligned type started there sits.
    let mut bent = straight_path(300.0);
    bent.quad_to((340.0, 50.0), (340.0, 90.0));
    let bent = PathData::from_bezpath(&bent);
    let len = craft_geom::ArcPath::new(&bent).len();
    let mut o = point("Wavelengths", plain.clone());
    o.runs = vec![TextRun::new("Wavelength", plain.clone()), TextRun::new("s", CharStyle { tracking: 2000.0, ..plain.clone() })];
    o.para.justify = Justify::Right;
    o.path_spacing = 10.0;
    o.kind = TextKind::OnPath { path: bent.clone(), start: 0.0, end: None };
    let right = layout(db(), &o);
    let s0 = right.glyphs[0].origin.x;
    assert!((right.glyphs[0].origin.y - 50.0).abs() < 1e-6 && s0 + right.glyphs[0].advance < 300.0, "the line starts on the straight part, at {s0}");
    assert!(right.glyphs.last().unwrap().origin.y > 50.0 + 1e-3, "the line ends on the bend");
    o.para.justify = Justify::Left;
    o.kind = TextKind::OnPath { path: bent, start: s0 / len, end: None };
    // (Left aligned, the tracking after the "s" runs past the path's end: it doesn't fit there.)
    let left = layout(db(), &o);
    assert_eq!(left.glyphs.len(), right.glyphs.len() - 1);
    for (r, l) in right.glyphs.iter().zip(&left.glyphs) {
        assert!((r.origin - l.origin).hypot() < 1e-6, "byte {}: right aligned at {:?}, left aligned from there at {:?}", r.byte, r.origin, l.origin);
    }
    // Text that doesn't fit is placed with the tracking counted, its glyphs spaced from there: with
    // Spacing on a path that bends near its start, overflowing right-aligned type sits as
    // left-aligned type does.
    let bent = |straight: f64| {
        let mut p = kurbo::BezPath::new();
        p.move_to((0.0, 90.0));
        p.quad_to((0.0, 50.0), (40.0, 50.0));
        p.line_to((40.0 + straight, 50.0));
        PathData::from_bezpath(&p)
    };
    let on = |o: &TextObject, path: PathData, justify: Justify| {
        let mut o = o.clone();
        o.para.justify = justify;
        o.kind = TextKind::OnPath { path, start: 0.0, end: None };
        layout(db(), &o)
    };
    let curve = craft_geom::ArcPath::new(&bent(0.0)).len();
    let whole = on(&o, bent(400.0), Justify::Left).path_fill.unwrap().0;
    // A path 10 pt shorter than the line: it fits with the tracking after the "s" left out.
    let short = bent(whole - 10.0 - curve);
    let (right, left) = (on(&o, short.clone(), Justify::Right), on(&o, short, Justify::Left));
    assert!(right.overflow && left.overflow && right.glyphs.len() == left.glyphs.len(), "both overflow alike");
    for (r, l) in right.glyphs.iter().zip(&left.glyphs) {
        assert!((r.origin - l.origin).hypot() < 1e-6, "byte {}: overflowing right aligned at {:?}, left aligned at {:?}", r.byte, r.origin, l.origin);
    }
}

/// Justification… Desired Glyph Scaling scales each glyph's advance with the tracking in it: an
/// aligned line leaves out its last character's tracking as scaled.
#[test]
fn an_aligned_line_leaves_out_its_last_tracking_as_glyph_scaling_sets_it() {
    let mut t = point("Wave", CharStyle { tracking: 400.0, ..style(20.0) });
    t.para.justify = Justify::Center;
    t.para.justification.glyph_scaling = [80.0, 90.0, 110.0];
    let lay = layout(db(), &t);
    let w: f64 = lay.glyphs.iter().map(|g| g.advance).sum();
    // 400/1000 of a 20 pt em, at 90%.
    let left_out = 8.0 * 0.9;
    assert!((lay.lines[0].trailing - left_out).abs() < 1e-9, "{}", lay.lines[0].trailing);
    assert!((lay.glyphs[0].origin.x + (w - left_out) / 2.0).abs() < 1e-6, "centred from {}", lay.glyphs[0].origin.x);
}

/// The factor tracking and manual kerning take from the Horizontal Scale: the scale in horizontal
/// type, 1 in vertical type and for a scale that isn't a positive number. A character standing
/// upright in vertical type takes the Vertical Scale instead.
#[test]
fn spacing_scale_is_the_horizontal_scale_of_horizontal_type() {
    let at = |h_scale: f64, vertical: bool| spacing_scale(&CharStyle { h_scale, ..style(20.0) }, vertical);
    assert_eq!(at(50.0, false), 0.5);
    assert_eq!(at(250.0, false), 2.5);
    assert_eq!(at(50.0, true), 1.0, "vertical type keeps the em");
    for junk in [0.0, -50.0, f64::NAN, f64::INFINITY] {
        assert_eq!(at(junk, false), 1.0, "{junk}");
        assert_eq!(upright_spacing_scale(&CharStyle { v_scale: junk, ..style(20.0) }), 1.0, "{junk}");
    }
    assert_eq!(upright_spacing_scale(&CharStyle { h_scale: 50.0, v_scale: 250.0, ..style(20.0) }), 2.5);
}

#[test]
fn underline_and_strikethrough_bars() {
    let mut t = point("ab", style(20.0));
    t.runs = vec![
        TextRun { text: "ab".into(), style: style(20.0), inline: None },
        TextRun { text: "cd".into(), style: CharStyle { underline: true, strikethrough: true, ..style(20.0) }, inline: None },
    ];
    let l = layout(db(), &t);
    let bars = decorations(&l, db(), &t);
    assert_eq!(bars.len(), 2, "one underline and one strikethrough: {bars:?}");
    assert!(bars.iter().all(|(run, _)| *run == 1), "only the styled run");
    let (under, strike) = (bars[0].1.bounding_box(), bars[1].1.bounding_box());
    // The bars span the run's glyphs: from "c" to the end of "d".
    let (c, d) = (&l.glyphs[2], &l.glyphs[3]);
    assert!((under.x0 - c.origin.x).abs() < 1e-6 && (under.x1 - d.origin.x - d.advance).abs() < 1e-6, "{under:?}");
    // y runs down: the underline sits below the baseline, the strikethrough above it, both thin.
    assert!(under.y0 > 0.0 && under.y1 < 5.0, "{under:?}");
    assert!(strike.y1 < 0.0 && strike.y0 > -10.0, "{strike:?}");
    assert!(under.height() < 3.0 && strike.height() < 3.0);
    // No bars for plain text.
    assert!(decorations(&layout(db(), &point("ab", style(20.0))), db(), &point("ab", style(20.0))).is_empty());
}

/// The letter of [`db_with_cff`]'s added font, a single upright box: its `CFF2` outline runs against
/// `glyf` ones, such as the stem of "I" in the default font.
const CFF: char = crate::test_fonts::VARIED_VERTICAL_GLYPH;

/// The bundled fonts and the family of [`CFF`]'s font.
fn db_with_cff() -> FontDb {
    let db = FontDb::with_font_dirs(vec![]);
    assert!(db.add_font(crate::test_fonts::cff2_vertical_metrics_font(0, 0, false).expect("the test font builds")) > 0);
    db
}

/// A 20 pt run of `ch` ([`CFF`] in its own font).
fn plain_run(ch: char) -> TextRun {
    let mut st = style(20.0);
    if ch == CFF {
        st.font_family = crate::test_fonts::VARIABLE_LIGATURE_CARET_FAMILY.into();
    }
    TextRun { text: ch.into(), style: st, inline: None }
}

fn struck_run(ch: char) -> TextRun {
    let mut run = plain_run(ch);
    run.style.strikethrough = true;
    run
}

/// Glyph `g`'s outline as its font draws it, in text space.
fn font_outline(db: &FontDb, g: &PositionedGlyph) -> kurbo::BezPath {
    g.xf * (*db.outline(&db.face_by_id(g.font_id).unwrap(), g.gid)).clone()
}

/// `CFF` outlines run against `glyf` ones: under a strikethrough, a letter of either kind stays
/// filled where the bar crosses it, in its run's path and in the whole type's, also when one type
/// object has both.
#[test]
fn a_strikethrough_leaves_letters_of_either_outline_format_filled() {
    let db = db_with_cff();
    for runs in [vec![struck_run(CFF)], vec![struck_run('I')], vec![struck_run(CFF), struck_run('I')], vec![struck_run('I'), struck_run(CFF)]] {
        let name: String = runs.iter().map(|r| r.text.as_str()).collect();
        let mut t = point("", style(20.0));
        t.runs = runs;
        let l = layout(&db, &t);
        let bars = decorations(&l, &db, &t);
        assert_eq!((l.glyphs.len(), bars.len()), (t.runs.len(), t.runs.len()), "{name}");
        let mut whole = l.to_bezpath();
        bars.iter().for_each(|(_, bar)| whole.extend(bar.iter()));
        for (g, (_, bar)) in l.glyphs.iter().zip(&bars) {
            // The bar is as long as the letter's advance, which can end before the middle of its outline.
            let crossing = g.outline.bounding_box().intersect(bar.bounding_box()).center();
            assert!(g.outline.winding(crossing) != 0 && bar.winding(crossing) != 0, "{name}, run {}: the bar crosses the letter", g.run);
            let mut run = g.outline.clone();
            run.extend(bar.iter());
            assert_ne!(run.winding(crossing), 0, "{name}, run {}: no hole in its own path", g.run);
            assert_ne!(whole.winding(crossing), 0, "{name}, run {}: no hole in the whole type's path", g.run);
        }
    }
}

/// Bars leave type whose outlines all run one way as its fonts draw it. In type that mixes both
/// ways, the fewer letters are turned round, an undecorated run's too.
#[test]
fn bars_turn_only_the_fewer_letters_of_type_that_mixes_directions() {
    let db = db_with_cff();
    assert!(font_outline(&db, &layout(&db, &TextObject { runs: vec![plain_run(CFF)], ..point("", style(20.0)) }).glyphs[0]).area() < 0.0);
    // The runs, and which of their letters are turned.
    let cases = [
        (vec![struck_run(CFF)], vec![false]),
        (vec![struck_run('I')], vec![false]),
        (vec![struck_run(CFF), plain_run('I'), plain_run(CFF)], vec![false, true, false]),
        (vec![struck_run('I'), plain_run(CFF), plain_run('I')], vec![false, true, false]),
        // Without bars nothing is turned.
        (vec![plain_run(CFF), plain_run('I')], vec![false, false]),
        // A struck line break draws no bar.
        (vec![plain_run(CFF), plain_run('I'), struck_run('\n')], vec![false, false]),
    ];
    for (runs, turned) in cases {
        let t = TextObject { runs, ..point("", style(20.0)) };
        let l = layout(&db, &t);
        let got: Vec<bool> = l.glyphs.iter().map(|g| g.outline.area() * font_outline(&db, g).area() < 0.0).collect();
        assert_eq!(got, turned, "{:?}", t.plain_text());
    }
    // Vertical type and type on a path draw no bars: nothing is turned there either.
    let mixed = TextObject { runs: vec![struck_run(CFF), struck_run('I')], ..point("", style(20.0)) };
    let path = PathData::from_bezpath(&kurbo::Line::new((0.0, 0.0), (200.0, 0.0)).to_path(0.1));
    for t in [TextObject { vertical: true, ..mixed.clone() }, TextObject { kind: TextKind::OnPath { path, start: 0.0, end: None }, ..mixed }] {
        let l = layout(&db, &t);
        assert!(l.glyphs[0].outline.area() < 0.0 && l.glyphs[1].outline.area() > 0.0, "vertical {}", t.vertical);
    }
}

#[test]
fn all_caps() {
    let a = width(&point("abc", CharStyle { all_caps: true, ..style(10.0) }));
    let b = width(&point("ABC", style(10.0)));
    assert!((a - b).abs() < 1e-9);
    let l = layout(db(), &point("\u{df}", CharStyle { all_caps: true, ..style(10.0) }));
    assert_eq!(l.glyphs.len(), 2, "ß -> SS");
}

#[test]
fn area_line_breaking_within_frame() {
    let frame = Rect::new(10.0, 10.0, 110.0, 400.0);
    let l = layout(db(), &area(LOREM, style(12.0), frame, Justify::Left));
    assert!(l.lines.len() > 3);
    assert!(!l.overflow);
    for line in &l.lines {
        assert!(line.x0 >= frame.x0 - 1e-6 && line.x1 <= frame.x1 + 1e-6, "{line:?}");
    }
    // Lines tile the text.
    for w in l.lines.windows(2) {
        assert_eq!(w[0].end, w[1].start);
    }
    assert_eq!(l.lines.last().unwrap().end, LOREM.len());
    // First baseline = frame top + ascent; subsequent lines advance by the leading.
    assert!((l.lines[0].baseline - (frame.y0 + l.lines[0].ascent)).abs() < 1e-6);
    assert!((l.lines[1].baseline - l.lines[0].baseline - 14.4).abs() < 1e-6);
    // Lines start at word boundaries.
    for line in &l.lines[1..] {
        assert_eq!(&LOREM[line.start - 1..line.start], " ");
    }
}

#[test]
fn area_overflow() {
    let small = layout(db(), &area(LOREM, style(12.0), Rect::new(0.0, 0.0, 100.0, 40.0), Justify::Left));
    assert!(small.overflow);
    assert!(!small.lines.is_empty() && small.lines.last().unwrap().end < LOREM.len());
    let big = layout(db(), &area(LOREM, style(12.0), Rect::new(0.0, 0.0, 1000.0, 400.0), Justify::Left));
    assert!(!big.overflow);
    assert_eq!(big.glyphs.len(), LOREM.chars().count());
}

#[test]
fn area_alignment_and_justify() {
    let frame = Rect::new(0.0, 0.0, 150.0, 400.0);
    let l = layout(db(), &area(LOREM, style(12.0), frame, Justify::Right));
    for line in &l.lines {
        assert!((line.x1 - frame.x1).abs() < 1e-6);
    }
    let l = layout(db(), &area(LOREM, style(12.0), frame, Justify::JustifyLeft));
    let n = l.lines.len();
    for line in &l.lines[..n - 1] {
        assert!((line.x0 - frame.x0).abs() < 1e-6 && (line.x1 - frame.x1).abs() < 1e-6, "{line:?}");
    }
    assert!(l.lines[n - 1].x1 < frame.x1 - 1.0, "last line not justified");
    let l = layout(db(), &area("Wide", style(12.0), frame, Justify::JustifyAll));
    assert!((l.lines[0].x1 - frame.x1).abs() < 1e-6);
}

/// Optical type takes the spaces its file gives after its characters, at any size and beside its
/// tracking, until it is edited. In a font that isn't here it is measured as other type is.
#[test]
fn optical_type_keeps_its_files_spaces_until_it_is_edited() {
    let optical = |size: f64| CharStyle { optical_kerning: true, ..style(size) };
    let advances = |t: &TextObject| layout(db(), t).glyphs.iter().map(|g| g.advance).collect::<Vec<_>>();
    // The space each letter of `t` has after it beyond its own width, in thousandths of an em.
    let spaces = |t: &TextObject, size: f64| -> Vec<f64> {
        let own = advances(&point("AVA", CharStyle { kerning: Some(0.0), ..style(size) }));
        let set = advances(t);
        assert_eq!((set.len(), own.len()), (3, 3));
        set.iter().zip(own).map(|(set, own)| ((set - own) / size * 1e6).round() / 1e3).collect()
    };
    let given = |spaces: &[(usize, f64)], unknown: &[usize]| Some(OpticalSpacing { spaces: spaces.to_vec(), unknown: unknown.to_vec() });
    let mut t = point("AVA", optical(20.0));
    let measured = spaces(&t, 20.0);
    assert!(measured[0] != 0.0 && measured[0] != -30.0, "the test needs other spaces than the font's own: {measured:?}");
    t.keep_source_spacing(given(&[(0, -30.0), (2, 7.0)], &[]), false);
    assert_eq!(spaces(&t, 20.0), [-30.0, 0.0, 0.0], "the last letter has no pair");
    // A file that gives no spaces has none, and a pair with manual kerning in the file is measured
    // once that is taken off.
    let mut unspaced = t.clone();
    unspaced.keep_source_spacing(given(&[], &[]), false);
    assert_eq!(spaces(&unspaced, 20.0), [0.0, 0.0, 0.0]);
    let mut unkerned = t.clone();
    for input in [given(&[(0, -30.0)], &[1]), given(&[(0, -30.0), (1, f64::MAX)], &[])] {
        unkerned.keep_source_spacing(input, false);
        assert_eq!(spaces(&unkerned, 20.0), [-30.0, measured[1], 0.0]);
    }
    let mut larger = t.clone();
    larger.runs[0].style.size = 50.0;
    larger.runs[0].style.tracking = 100.0;
    assert_eq!(spaces(&larger, 50.0), [70.0, 100.0, 100.0]);
    let mut scaled = t.clone();
    scaled.xf = Affine::scale_non_uniform(4.0, 2.0);
    assert!(scaled.scale_text_attributes());
    assert!(scaled.source_spacing_in_use().is_some(), "its scale takes its spaces along");
    // Another run of the same letters, and a font or a style of one that isn't here.
    let mut edited = t.clone();
    edited.runs[0].text = "VAV".into();
    assert_eq!(advances(&edited), advances(&point("VAV", optical(20.0))));
    for (family, face) in [("No Such Font", "Regular"), ("Source Sans 3", "Fraktur")] {
        let mut substituted = point("AVA", CharStyle { font_family: family.into(), font_style: face.into(), ..optical(20.0) });
        let plain = advances(&substituted);
        substituted.keep_source_spacing(given(&[(0, -30.0)], &[]), false);
        assert_eq!(advances(&substituted), plain, "{family} {face}");
    }
    // An exact family and style can still resolve to a different face than the file names.
    let face = db().style_face(&optical(20.0)).unwrap();
    let own_name = face.postscript_names().into_iter().next().unwrap().to_ascii_lowercase();
    for (name, expected) in [("MissingTestFace-Regular", measured.as_slice()), (own_name.as_str(), [-30.0, 0.0, 0.0].as_slice())] {
        let mut named = point("AVA", CharStyle { font_postscript: Some(name.into()), ..optical(20.0) });
        named.keep_source_spacing(given(&[(0, -30.0)], &[]), false);
        assert_eq!(spaces(&named, 20.0), expected, "{name}");
    }
    for (version, expected) in [("MissingTestFontVersion", measured.as_slice()), (face.version.as_str(), [-30.0, 0.0, 0.0].as_slice())] {
        let mut versioned = point("AVA", CharStyle { font_version: Some(version.into()), ..optical(20.0) });
        versioned.keep_source_spacing(given(&[(0, -30.0)], &[]), false);
        assert_eq!(spaces(&versioned, 20.0), expected, "{version}");
    }
    // A ligature has the space after its last letter, and one within it is not used.
    let mut ligature = point("fin", CharStyle { optical_kerning: true, ..serif(20.0) });
    ligature.keep_source_spacing(given(&[], &[]), false);
    let own = advances(&ligature);
    ligature.keep_source_spacing(given(&[(0, 90.0), (1, 40.0)], &[]), false);
    let set = advances(&ligature);
    assert_eq!((own.len(), set.len()), (2, 2));
    assert!((set[0] - own[0] - 0.8).abs() < 1e-6 && (set[1] - own[1]).abs() < 1e-6, "{own:?} {set:?}");
}

/// Type whose file draws a glyph for each letter forms no ligature, even one its style asks for.
#[test]
fn type_its_file_sets_letter_by_letter_forms_no_ligatures() {
    for features in [vec![], vec!["liga".to_string(), "dlig".to_string()]] {
        let mut t = point("fi", CharStyle { features, ..serif(20.0) });
        assert_eq!(layout(db(), &t).glyphs.len(), 1);
        let opts = LayoutOptions { features: OtFeatures { separate: true, ..OtFeatures::default() }, ..LayoutOptions::default() };
        assert_eq!(layout_with(db(), &t, &opts).glyphs.len(), 2);
        t.keep_source_spacing(None, true);
        assert_eq!(layout(db(), &t).glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>(), [(0, 1), (1, 1)]);
        t.runs[0].text = "fit".into();
        assert_eq!(layout(db(), &t).glyphs.len(), 2, "the ligature forms once the text is edited");
    }
}

/// Area type in a frame `width` wide that keeps the lines `ends` and `hyphens` of its file.
fn from_file(width: f64, ends: Vec<usize>, hyphens: Vec<usize>) -> TextObject {
    let mut t = area(LOREM, style(12.0), Rect::new(0.0, 0.0, width, 400.0), Justify::Left);
    t.keep_source_lines(ends, hyphens);
    t
}

fn line_ends(t: &TextObject) -> Vec<usize> {
    layout(db(), t).lines.iter().map(|l| l.end).collect()
}

/// Type breaks its lines where its file did until what decides them is edited. The breaks here are
/// those of a frame a little narrower, which this frame's own aren't.
#[test]
fn area_type_keeps_its_files_lines_until_they_are_edited() {
    let source = line_ends(&from_file(200.0, vec![], vec![]));
    let own = line_ends(&from_file(212.0, vec![], vec![]));
    assert_ne!(source, own, "the frames compose the text alike: the test needs other widths");
    let t = from_file(212.0, source.clone(), vec![]);
    assert_eq!(line_ends(&t), source);
    // The document's copy of it does too.
    let saved: TextObject = serde_json::from_str(&serde_json::to_string(&t).unwrap()).unwrap();
    assert_eq!(line_ends(&saved), source);
    // Its colour, its place and a deeper frame leave its lines alone, and its scale takes them along.
    let mut painted = t.clone();
    let tail = painted.runs[0].text.split_off(20);
    let mut red = painted.runs[0].clone();
    red.text = tail;
    red.style.fill = vectorcraft_doc::color::Paint::None;
    red.style.underline = true;
    painted.runs.push(red);
    painted.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(30.0, 40.0, 242.0, 700.0).to_path(0.1)) };
    assert_eq!(line_ends(&painted), source);
    let mut scaled = t.clone();
    scaled.xf = Affine::scale(3.0);
    assert!(scaled.scale_text_attributes());
    assert_eq!(line_ends(&scaled), source);
    // Its text, its tracking and its frame's width don't.
    let mut typed = t.clone();
    typed.runs[0].text.push('!');
    assert!(typed.source_lines_in_use().is_none());
    let mut tracked = t.clone();
    tracked.runs[0].style.tracking = 5.0;
    assert!(tracked.source_lines_in_use().is_none());
    let mut wider = t.clone();
    wider.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 216.0, 400.0).to_path(0.1)) };
    assert_eq!(line_ends(&wider), line_ends(&from_file(216.0, vec![], vec![])));
}

/// A word the file splits is split there, with a hyphen, wherever our own hyphenation would.
#[test]
fn a_word_a_file_hyphenates_is_split_where_the_file_splits_it() {
    let own = line_ends(&from_file(200.0, vec![], vec![]));
    // Two letters of the second line's first word go up to the first line.
    let word = LOREM[own[0]..].len() - LOREM[own[0]..].trim_start().len();
    let split = own[0] + word + 2;
    let mut ends = own;
    ends[0] = split;
    let first_line = |hyphens| {
        let mut t = from_file(218.0, vec![], vec![]);
        t.para.hyphenate = false;
        t.keep_source_lines(ends.clone(), hyphens);
        let line = &layout(db(), &t).lines[0];
        (line.end, line.x1)
    };
    let ((end, with_hyphen), (plain_end, plain)) = (first_line(vec![split]), first_line(vec![]));
    assert_eq!((end, plain_end), (split, split));
    assert!(with_hyphen > plain, "a hyphen is drawn after it");
}

/// Lines that don't suit the room there is aren't kept: too wide for it (a wider font stands in), or
/// so short that the next word fits (the object they wrapped round is gone), or not the text's.
#[test]
fn a_files_lines_that_do_not_suit_the_frame_are_composed_again() {
    let own = |width| line_ends(&from_file(width, vec![], vec![]));
    for (width, of) in [(120.0, 200.0), (300.0, 150.0)] {
        assert_eq!(line_ends(&from_file(width, own(of), vec![])), own(width), "{width}");
    }
    for bad in [vec![0, 0, 5], vec![40, 20], vec![usize::MAX], vec![9999, 3]] {
        assert_eq!(line_ends(&from_file(200.0, bad.clone(), bad)).last(), Some(&LOREM.len()));
    }
}

/// Justified type keeps a line that fits only with its word spaces closed, inside the frame, and
/// with it the paragraph's other lines.
#[test]
fn a_tight_justified_line_keeps_its_files_lines() {
    let made = |width: f64, justify| {
        let mut t = area(LOREM, style(12.0), Rect::new(0.0, 0.0, width, 400.0), justify);
        t.para.composer = Composer::SingleLine;
        t
    };
    let kept = |width: f64, justify, ends: &[usize]| {
        let mut t = made(width, justify);
        t.keep_source_lines(ends.to_vec(), vec![]);
        t
    };
    // The lines of a frame a little wider, too long for this one unless their spaces close.
    let (width, source) = (150..260)
        .map(f64::from)
        .map(|w| (w, line_ends(&made(w * 1.015, Justify::Left))))
        .find(|(w, source)| line_ends(&kept(*w, Justify::Left, source)) != *source && line_ends(&kept(*w, Justify::JustifyLeft, source)) == *source)
        .expect("a width whose lines fit only closed");
    let t = kept(width, Justify::JustifyLeft, &source);
    assert_ne!(line_ends(&made(width, Justify::JustifyLeft)), source, "the frame's own lines");
    let inside = layout(db(), &t).lines.iter().filter(|l| l.x1 <= width + 0.01).count();
    assert_eq!(inside, source.len(), "{width}: every line in the frame");
}

/// A line that ends at a soft hyphen draws the hyphen there.
#[test]
fn a_files_line_that_ends_at_a_soft_hyphen_draws_it() {
    let text = "Small wooden har\u{ad}bor boats leave twice a day";
    let end = text.find('\u{ad}').unwrap() + 2;
    let first = |hyphens| {
        let mut t = area(text, style(12.0), Rect::new(0.0, 0.0, 100.0, 400.0), Justify::Left);
        let whole = line_ends(&t);
        let mut ends = vec![end];
        ends.extend(whole.into_iter().filter(|&e| e > end));
        t.keep_source_lines(ends, hyphens);
        let line = &layout(db(), &t).lines[0];
        (line.end, line.x1)
    };
    let ((with, wide), (without, narrow)) = (first(vec![end]), first(vec![]));
    assert_eq!((with, without), (end, end));
    assert!(wide > narrow, "{wide} {narrow}");
}

/// A new frame of the file's own keeps its lines in use; after an edit put them out of use, it
/// doesn't bring them back.
#[test]
fn a_reframed_type_keeps_its_files_lines_in_use() {
    let frame = |w: f64| PathData::from_bezpath(&Rect::new(0.0, 0.0, w, 400.0).to_path(0.1));
    let source = line_ends(&from_file(200.0, vec![], vec![]));
    let mut t = from_file(200.0, source.clone(), vec![]);
    assert!(t.reframe(frame(200.5)).is_some());
    assert_eq!(t.source_lines_in_use().map(|l| &l.ends), Some(&source));
    t.runs[0].text.push('!');
    t.reframe(frame(201.0));
    assert!(t.source_lines_in_use().is_none());
    assert!(point("one", style(12.0)).reframe(frame(10.0)).is_none());
}

/// `t` as a file that gives no composer has it.
fn without_composer(mut t: TextObject) -> TextObject {
    t.source_lines.iter_mut().for_each(|lines| lines.composer_unset = true);
    t
}

/// Type whose file broke it line by line, and gives no composer, takes the Single-line Composer and
/// keeps the file's lines; type the Every-line Composer breaks as the file did stays as it is, and so
/// does type whose file gives its composer.
#[test]
fn type_from_a_file_without_a_composer_takes_the_one_that_finds_its_lines() {
    let with = |width: f64, composer| {
        let mut t = from_file(width, vec![], vec![]);
        t.para.composer = composer;
        line_ends(&t)
    };
    let (width, single) = (150..260)
        .map(|w| (f64::from(w), with(f64::from(w), Composer::SingleLine)))
        .find(|(w, single)| *single != with(*w, Composer::EveryLine))
        .expect("a width the composers differ at");
    let mut t = from_file(width, single.clone(), vec![]);
    assert!(!take_source_composer(db(), &mut t) && t.para.composer == Composer::EveryLine);
    let mut t = without_composer(t);
    assert!(take_source_composer(db(), &mut t));
    assert_eq!((t.para.composer, line_ends(&t)), (Composer::SingleLine, single));
    let mut t = without_composer(from_file(width, with(width, Composer::EveryLine), vec![]));
    assert!(!take_source_composer(db(), &mut t) && t.para.composer == Composer::EveryLine);
}

/// Lines that end at a forced break or with the text, after a space or not, are found by either
/// composer: they don't help the Single-line Composer to half of the file's breaks.
#[test]
fn forced_line_ends_are_no_breaks_a_composer_finds() {
    let text = format!("{}{LOREM} ", "A \n".repeat(6));
    let with = |width: f64, composer| {
        let mut t = area(&text, style(12.0), Rect::new(0.0, 0.0, width, 1000.0), Justify::Left);
        t.para.composer = composer;
        t
    };
    // A break that only the Single-line Composer finds, past the first word.
    let first = text.len() - LOREM.len() - 1;
    let (mut t, own) = (150..260)
        .find_map(|w| {
            let (t, single) = (with(f64::from(w), Composer::EveryLine), line_ends(&with(f64::from(w), Composer::SingleLine)));
            let every = line_ends(&t);
            let own = single.into_iter().find(|end| *end > first + 5 && *end < text.len() - 1 && !every.contains(end))?;
            Some((t, own))
        })
        .expect("a width the composers differ at");
    let forced = (1..=6).map(|k| k * 3);
    // With two breaks neither composer finds, it is one of three.
    for (wraps, taken) in [(vec![own], true), (vec![first + 1, first + 2, own], false)] {
        t.keep_source_lines(forced.clone().chain(wraps).chain([text.len()]).collect(), vec![]);
        assert_eq!(take_source_composer(db(), &mut without_composer(t.clone())), taken);
    }
}

/// Vertical type and type with right-to-left text don't keep their file's lines, so they keep their
/// composer too.
#[test]
fn vertical_and_right_to_left_type_from_a_file_keep_their_composer() {
    use vectorcraft_doc::ParaDirection::RightToLeft;
    let sets: [fn(&mut TextObject); 3] = [
        |t| t.para.direction = Some(RightToLeft),
        |t| t.runs[0].style.char_direction = Some(RightToLeft),
        |t| t.runs[0].text.insert_str(0, "\u{5d0} "),
    ];
    for (k, set) in sets.into_iter().enumerate() {
        let with = |width: f64, composer| {
            let mut t = from_file(width, vec![], vec![]);
            set(&mut t);
            t.para.composer = composer;
            t
        };
        let (mut t, single) = (150..260)
            .map(|w| (with(f64::from(w), Composer::EveryLine), line_ends(&with(f64::from(w), Composer::SingleLine))))
            .find(|(t, single)| *single != line_ends(t))
            .expect("a width the composers differ at");
        t.keep_source_lines(single, vec![]);
        let mut t = without_composer(t);
        assert!(t.source_lines_in_use().is_some());
        assert!(!take_source_composer(db(), &mut t) && t.para.composer == Composer::EveryLine, "{k}");
    }
    let mut t = from_file(200.0, vec![], vec![]);
    t.vertical = true;
    t.keep_source_lines(line_ends(&from_file(180.0, vec![], vec![])), vec![]);
    let mut t = without_composer(t);
    assert!(!take_source_composer(db(), &mut t) && t.para.composer == Composer::EveryLine);
}

/// The lines a file laid out in a round frame are as wide as the frame is from nine tenths of their
/// cap height above their baselines down to them: they stay where the file has them, the first one at
/// the frame's top. The words are of one width, so a line holds as many as its chord of the circle.
#[test]
fn a_round_frame_keeps_the_files_lines_from_its_top() {
    use vectorcraft_doc::FirstBaseline;
    const RADIUS: f64 = 100.0;
    let word = width(&point("nnn", style(12.0)));
    let step = width(&point("nnn nnn", style(12.0))) - word;
    // The cap height of the bundled font is no more than 0.73 em.
    let up = 0.9 * 0.73 * 12.0;
    let half = |y: f64| (RADIUS * RADIUS - (RADIUS - y).powi(2)).sqrt();
    let baselines: Vec<f64> = (0..10).map(|k| 8.6 + 14.4 * f64::from(k)).collect();
    let mut ends = vec![];
    for b in &baselines {
        let chord = 2.0 * half(b - up).min(half(*b)) - 0.3;
        let words = ((chord - word) / step).floor() as usize + 1;
        ends.push(ends.last().copied().unwrap_or(0) + 4 * words);
    }
    let text = "nnn ".repeat(ends.last().unwrap() / 4);
    let mut t = area(&text, style(12.0), Rect::new(0.0, 0.0, 200.0, 200.0), Justify::Left);
    // With an anchor at its top, which is exactly at 0.
    t.kind = TextKind::Area { frame: craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 2.0 * RADIUS, 2.0 * RADIUS)) };
    t.para.hyphenate = false;
    (t.area.first_baseline, t.area.first_baseline_min) = (FirstBaseline::Fixed, 8.6);
    let composed = line_ends(&t);
    t.keep_source_lines(ends.clone(), vec![]);
    assert_ne!(composed, ends, "the frame's own lines are others");
    let laid = layout(db(), &t);
    assert_eq!(laid.lines.iter().map(|l| l.end).collect::<Vec<_>>(), ends);
    for (line, want) in laid.lines.iter().zip(&baselines) {
        assert!((line.baseline - want).abs() < 1e-6, "{} for {want}", line.baseline);
    }
    // A heading of one line stands at the top too, whatever follows it.
    t.runs[0].text = "nnn\nnnn".into();
    t.keep_source_lines(vec![4, 7], vec![]);
    let heading = layout(db(), &t).lines.first().map(|l| (l.end, l.baseline));
    assert!(heading.is_some_and(|(end, b)| end == 3 && (b - 8.6).abs() < 1e-6), "{heading:?}");
}

/// New type in a round frame is measured by its cap height, as lines kept from a file are: its first
/// line stands at the frame's top. Without the setting, as in a document from before it, the first
/// line goes down to where its ascent has room. The setting changes no line of a rectangle or of
/// vertical type.
#[test]
fn new_type_in_a_round_frame_starts_at_its_top() {
    use vectorcraft_doc::{Composer, FirstBaseline};
    const FIRST: f64 = 8.6;
    let made = |round: bool, vertical: bool, caps: bool| {
        let mut t = area(&"nnn ".repeat(60), style(12.0), Rect::new(0.0, 0.0, 200.0, 200.0), Justify::Left);
        if round {
            t.kind = TextKind::Area { frame: craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0)) };
        }
        (t.para.hyphenate, t.para.composer) = (false, Composer::SingleLine);
        (t.area.first_baseline, t.area.first_baseline_min) = (FirstBaseline::Fixed, FIRST);
        (t.vertical, t.cap_height_lines) = (vertical, caps);
        t
    };
    let lines = |t: &TextObject| layout(db(), t).lines.iter().map(|l| (l.end, l.baseline)).collect::<Vec<_>>();
    let top = |t: &TextObject| lines(t).first().map_or(f64::NAN, |l| l.1);
    let (new, mut old) = (made(true, false, true), made(true, false, false));
    assert!((top(&new) - FIRST).abs() < 1e-6, "{}", top(&new));
    assert!(top(&old) > FIRST + 1.0, "{}", top(&old));
    // The same lines, kept from a file, are placed alike with the setting off.
    old.keep_source_lines(line_ends(&new), vec![]);
    assert_eq!(line_ends(&old), line_ends(&new));
    assert!((top(&old) - FIRST).abs() < 1e-6, "{}", top(&old));
    for (round, vertical) in [(false, false), (false, true), (true, true)] {
        let same = lines(&made(round, vertical, false));
        assert!(same.len() > 1, "round {round}, vertical {vertical}: {same:?}");
        assert_eq!(lines(&made(round, vertical, true)), same, "round {round}, vertical {vertical}");
    }
}

/// A source that sets a last line whose descent passes its frame's bottom: the frame grows from its
/// bottom by its lines' deepest descent plus 0.05 pt, so that line shows, and only as many lines as
/// the source has.
#[test]
fn fit_source_lines_keeps_the_last_lines_the_source_sets() {
    let text = "one\ntwo\nthree";
    let tall = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left));
    let third = &tall.lines[2];
    // The third baseline is in the frame, its descent isn't.
    let frame = Rect::new(0.0, 0.0, 200.0, third.baseline + third.descent / 2.0);
    let mut t = area(text, style(12.0), frame, Justify::Left);
    let short = layout(db(), &t);
    assert!(short.overflow && short.lines.len() == 2);
    // A source with no more lines than fit leaves the frame as it is.
    assert!(!fit_source_lines(db(), &mut t, 2));
    assert_eq!(layout(db(), &t).lines.len(), 2);
    assert!(fit_source_lines(db(), &mut t, 3));
    let fitted = layout(db(), &t);
    assert!(!fitted.overflow && fitted.lines.len() == 3);
    let TextKind::Area { frame: grown } = &t.kind else { panic!("area type") };
    let grown = grown.bounds().unwrap();
    assert!(grown.y0 == frame.y0 && grown.y1 > frame.y1 && grown.y1 <= frame.y1 + third.descent + 0.1, "{grown:?}");
    // Fitted, nothing more to do.
    assert!(!fit_source_lines(db(), &mut t, 3));
    // More than a descent short: a line the source can't have set in its frame stays out.
    let frame = Rect::new(0.0, 0.0, 200.0, tall.lines[1].baseline + tall.lines[1].descent + 1.0);
    let mut t = area(text, style(12.0), frame, Justify::Left);
    assert!(!fit_source_lines(db(), &mut t, 3));
    // Point type and vertical type aren't fitted.
    let mut p = point(text, style(12.0));
    assert!(!fit_source_lines(db(), &mut p, 9));
}

/// #2769: a source whose lines are each a little shorter than they are here sets a last line more
/// than a descent past the frame's bottom: the frame grows from its bottom by the least that lays
/// the source's lines out, and only as many as the source has.
#[test]
fn fit_lines_grows_the_frame_until_the_source_s_lines_fit() {
    let text = "one\ntwo\nthree";
    let tall = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left));
    let need = tall.lines[2].baseline + tall.lines[2].descent;
    // More than a descent short: fit_source_lines leaves it, fit_lines doesn't.
    let frame = Rect::new(0.0, 0.0, 200.0, tall.lines[1].baseline + tall.lines[1].descent + 1.0);
    let mut t = area(text, style(12.0), frame, Justify::Left);
    assert!(!fit_source_lines(db(), &mut t, 3));
    // A source with no more lines than fit leaves the frame as it is.
    assert!(!fit_lines(db(), &mut t, 2));
    assert!(fit_lines(db(), &mut t, 3));
    let fitted = layout(db(), &t);
    assert!(!fitted.overflow && fitted.lines.len() == 3);
    let TextKind::Area { frame: grown } = &t.kind else { panic!("area type") };
    let grown = grown.bounds().unwrap();
    assert!(grown.y0 == frame.y0 && grown.y1 > need - 0.5 && grown.y1 < need + 0.5, "{grown:?}, needs {need}");
    // Fitted, nothing more to do.
    assert!(!fit_lines(db(), &mut t, 3));
    // A source that sets two of the three lines keeps the third overset.
    let mut t = area(text, style(12.0), frame, Justify::Left);
    assert!(!fit_lines(db(), &mut t, 2));
    // Point type and vertical type aren't fitted.
    let mut p = point(text, style(12.0));
    assert!(!fit_lines(db(), &mut p, 9));
    let mut v = area(text, style(12.0), frame, Justify::Left);
    v.vertical = true;
    assert!(!fit_lines(db(), &mut v, 9));
}

/// A frame that isn't a rectangle has other widths once it is taller: type made taller for its
/// source's lines, by their descent or by the search, still keeps the lines its file has.
#[test]
fn fit_lines_keeps_the_files_lines_in_use_in_a_shaped_frame() {
    let text = "one\ntwo\nthree";
    let shaped = |height: f64| {
        let mut t = area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, height), Justify::Left);
        let mut outline = kurbo::BezPath::new();
        outline.move_to((0.0, 0.0));
        outline.line_to((200.0, 0.0));
        outline.line_to((199.0, height));
        outline.line_to((0.0, height));
        outline.close_path();
        t.kind = TextKind::Area { frame: PathData::from_bezpath(&outline) };
        t
    };
    let tall = layout(db(), &shaped(400.0));
    assert_eq!(tall.lines.len(), 3);
    let (second, third) = (&tall.lines[1], &tall.lines[2]);
    for (height, by_descent) in [(third.baseline + third.descent / 2.0, true), (second.baseline + second.descent + 1.0, false)] {
        let mut t = shaped(height);
        t.keep_source_lines(tall.lines.iter().map(|l| l.end).collect(), vec![]);
        assert_eq!(layout(db(), &t).lines.len(), 2, "{height}");
        assert_eq!(fit_source_lines(db(), &mut t.clone(), 3), by_descent, "{height}");
        assert!(fit_lines(db(), &mut t, 3), "{height}");
        assert!(t.source_lines_in_use().is_some(), "{height}: the file's lines are still in use");
        assert_eq!(line_ends(&t), line_ends(&shaped(400.0)), "{height}");
    }
}

/// #2769: in a frame of two columns, four lines alike gain their second line in each column at
/// one height, so no height shows three. A source that sets three keeps its frame, rather than
/// showing the fourth line it keeps overset; a source that sets four gets them.
#[test]
fn fit_lines_never_shows_more_lines_than_the_source() {
    let text = "one\ntwo\nthree\nfour";
    let tall = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left));
    let frame = Rect::new(0.0, 0.0, 200.0, tall.lines[0].baseline + tall.lines[0].descent + 1.0);
    let columns = |frame: Rect| {
        let mut t = area(text, style(12.0), frame, Justify::Left);
        (t.area.columns, t.area.gutter) = (2, 0.0);
        t
    };
    let mut t = columns(frame);
    assert_eq!(layout(db(), &t).lines.len(), 2);
    let before = t.kind.clone();
    assert!(!fit_lines(db(), &mut t, 3));
    assert_eq!(t.kind, before);
    assert!(fit_lines(db(), &mut t, 4));
    let fitted = layout(db(), &t);
    assert!(!fitted.overflow && fitted.lines.len() == 4);
}

/// #2769: the frame grows to the last line the source sets and leaves the lines after it overset,
/// whether the growth by a descent shows none, some or all of the lines that are missing.
#[test]
fn fit_lines_goes_past_the_descent_and_leaves_the_source_s_overset_lines() {
    let text = "one\ntwo\nthree\nfour\nfive";
    let tall = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left));
    let bottom = |line: usize| tall.lines[line].baseline + tall.lines[line].descent;
    let frame = |height: f64| area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, height), Justify::Left);
    let shown = |t: &TextObject| {
        let laid = layout(db(), t);
        (laid.lines.len(), laid.overflow)
    };
    // Two of the five lines show, and a descent more shows none: the source's third is the last.
    let mut t = frame(bottom(1) + 1.0);
    assert_eq!(shown(&t), (2, true));
    assert!(fit_lines(db(), &mut t, 3));
    assert_eq!(shown(&t), (3, true));
    // A descent more shows the third line but not the source's fourth.
    let short = bottom(2) - tall.lines[2].descent / 2.0;
    let mut by_descent = frame(short);
    assert!(fit_source_lines(db(), &mut by_descent, 4));
    assert_eq!(shown(&by_descent), (3, true));
    let mut t = frame(short);
    assert!(fit_lines(db(), &mut t, 4));
    assert_eq!(shown(&t), (4, true));
    // A descent more shows all the source sets: the frame is the one it gives.
    let mut t = frame(short);
    assert!(fit_lines(db(), &mut t, 3));
    assert_eq!(t.kind, by_descent.kind);
}

/// #2769: a frame of two rows, each too short for a line, shows nothing. It is taller than a line,
/// so `fit_first_line` leaves it, and `fit_lines` grows it until the source's lines show. A source
/// that sets no line in it keeps it as it is.
#[test]
fn fit_lines_grows_a_frame_of_rows_that_shows_no_line() {
    let mut t = area("one\ntwo", style(12.0), Rect::new(0.0, 0.0, 200.0, 20.0), Justify::Left);
    (t.area.rows, t.area.row_gutter) = (2, Some(0.0));
    let short = t.kind.clone();
    assert!(layout(db(), &t).lines.is_empty());
    assert!(!fit_first_line(db(), &mut t));
    assert!(!fit_source_lines(db(), &mut t, 2));
    assert!(!fit_lines(db(), &mut t, 0));
    assert_eq!(t.kind, short);
    assert!(fit_lines(db(), &mut t, 2));
    let fitted = layout(db(), &t);
    assert!(!fitted.overflow && fitted.lines.len() == 2);
}

/// #2769: a frame that narrows to a point has room for the second line only once it is much taller
/// than that line needs, its sides steeper. It stays as it is.
#[test]
fn fit_lines_does_not_stretch_a_shaped_frame_far_past_its_lines() {
    let mut boxed = area("i\ni", style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left);
    (boxed.para.left_indent, boxed.para.right_indent) = (90.0, 90.0);
    let tall = layout(db(), &boxed);
    let wedge = |height: f64| {
        let mut path = BezPath::new();
        path.move_to((0.0, 0.0));
        path.line_to((200.0, 0.0));
        path.line_to((100.0, height));
        path.close_path();
        TextObject { kind: TextKind::Area { frame: PathData::from_bezpath(&path) }, ..boxed.clone() }
    };
    // A line needs room as wide as its ascent between the indents, across its whole height: the
    // frame height at which each of the two lines has it.
    let need = |line: usize| {
        let l = &tall.lines[line];
        (l.baseline + l.descent) * 200.0 / (200.0 - 180.0 - l.ascent)
    };
    let short = need(0) * 1.1;
    let mut t = wedge(short);
    let laid = layout(db(), &t);
    assert!(laid.lines.len() == 1 && laid.overflow);
    assert_eq!(layout(db(), &wedge(need(1) * 1.1)).lines.len(), 2);
    assert!(need(1) - short > 100.0, "far more than the 14.4 pt a line takes");
    let before = t.kind.clone();
    assert!(!fit_lines(db(), &mut t, 2));
    assert_eq!(t.kind, before);
}

/// The room the search gives a line is the line's own: a gap between two rows, each holding one
/// line, adds nothing to it, and space around a paragraph does.
#[test]
fn a_line_s_room_leaves_out_the_gap_between_rows() {
    use crate::layout::line_pitch;
    let mut t = area("one\ntwo", style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left);
    let together = layout(db(), &t);
    let pitch = line_pitch(&t, &together);
    (t.area.rows, t.area.row_gutter) = (2, Some(360.0));
    let apart = layout(db(), &t);
    assert_eq!(apart.lines.len(), 2);
    assert!(apart.lines[1].baseline - apart.lines[0].baseline > 360.0);
    assert_eq!(line_pitch(&t, &apart), pitch);
    t.para.space_before = 30.0;
    assert!(line_pitch(&t, &apart) > pitch + 29.0);
}

/// The search has room for lines set apart by a paragraph's Auto Leading share: at 500%, lines of
/// 12 pt type are 60 pt apart, so the third is far past twice the room 120% would give.
#[test]
fn fit_lines_reaches_lines_a_large_auto_leading_sets_apart() {
    let mut t = area("one\ntwo\nthree", style(12.0), Rect::new(0.0, 0.0, 200.0, 20.0), Justify::Left);
    t.para.justification.auto_leading = 500.0;
    let laid = layout(db(), &t);
    assert!(laid.lines.len() == 1 && laid.overflow);
    assert!(fit_lines(db(), &mut t, 3));
    let fitted = layout(db(), &t);
    assert!(!fitted.overflow && fitted.lines.len() == 3);
    assert!((fitted.lines[2].baseline - fitted.lines[0].baseline - 120.0).abs() < 1e-6);
}

/// A line takes its height whatever its leading: at 10% Auto Leading, 1 pt set or a Vertical Scale of
/// 1000%, a frame of rows that shows no line still grows until each row has room for one.
#[test]
fn fit_lines_gives_a_line_of_tight_leading_its_height() {
    let mut auto = area("one", style(12.0), Rect::new(0.0, 0.0, 200.0, 20.0), Justify::Left);
    (auto.area.rows, auto.area.row_gutter) = (4, Some(0.0));
    let (mut set, mut tall) = (auto.clone(), auto.clone());
    auto.para.justification.auto_leading = 10.0;
    set.runs[0].style.leading = Some(1.0);
    tall.runs[0].style.v_scale = 1000.0;
    for mut t in [auto, set, tall] {
        assert!(layout(db(), &t).lines.is_empty());
        assert!(fit_lines(db(), &mut t, 1));
        let fitted = layout(db(), &t);
        assert!(!fitted.overflow && fitted.lines.len() == 1);
    }
}

/// Each character's Auto leading is its own paragraph's share of its size, also where one run holds
/// several paragraphs and where the last paragraph is empty.
#[test]
fn a_line_s_room_takes_each_paragraph_s_own_auto_leading() {
    use crate::layout::line_pitch;
    let share = |auto_leading: f64| {
        let mut p = vectorcraft_doc::ParaStyle::default();
        p.justification.auto_leading = auto_leading;
        p
    };
    let pitch = |t: &TextObject| line_pitch(t, &layout(db(), t));
    let frame = Rect::new(0.0, 0.0, 400.0, 400.0);
    // One run over three paragraphs, the last one at 500%: 60 pt.
    let mut t = area("one\ntwo\nthree", style(12.0), frame, Justify::Left);
    t.set_paragraph_styles(vec![share(120.0), share(120.0), share(500.0)]);
    assert!((pitch(&t) - 60.0).abs() < 1e-6, "{}", pitch(&t));
    // The same with nothing in the last paragraph.
    let mut t = area("one\ntwo\n", style(12.0), frame, Justify::Left);
    t.set_paragraph_styles(vec![share(120.0), share(120.0), share(500.0)]);
    assert!((pitch(&t) - 60.0).abs() < 1e-6, "{}", pitch(&t));
    // Large type at 120% beside small type at 500% (30 pt): the large type's, not 500% of it.
    let mut t = area("one\n", style(40.0), frame, Justify::Left);
    t.runs.push(TextRun::new("two", style(6.0)));
    t.set_paragraph_styles(vec![share(120.0), share(500.0)]);
    assert!(pitch(&t) >= 48.0 && pitch(&t) < 80.0, "{}", pitch(&t));
}

/// Type that isn't missing lines is laid out once.
#[test]
fn fit_lines_lays_out_type_that_shows_its_lines_once() {
    let text = "one\ntwo";
    let mut t = area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left);
    let before = crate::test_fonts::layouts_on_this_thread();
    assert!(!fit_lines(db(), &mut t, 9));
    assert_eq!(crate::test_fonts::layouts_on_this_thread() - before, 1);
}

#[test]
fn indents_and_paragraph_spacing() {
    let frame = Rect::new(0.0, 0.0, 200.0, 400.0);
    let mut t = area("para one\npara two", style(10.0), frame, Justify::Left);
    t.para.left_indent = 10.0;
    t.para.first_line_indent = 5.0;
    t.para.space_before = 6.0;
    let l = layout(db(), &t);
    assert!((l.lines[0].x0 - 15.0).abs() < 1e-9);
    assert!((l.lines[1].baseline - l.lines[0].baseline - 18.0).abs() < 1e-9);
}

#[test]
fn each_paragraph_has_its_own_attributes() {
    let frame = Rect::new(0.0, 0.0, 200.0, 400.0);
    let mut t = area("left\ncentred\nright", style(10.0), frame, Justify::Left);
    let centred = vectorcraft_doc::ParaStyle { justify: Justify::Center, space_before: 20.0, ..Default::default() };
    let right = vectorcraft_doc::ParaStyle { justify: Justify::Right, left_indent: 7.0, ..Default::default() };
    t.set_paragraph_styles(vec![t.para.clone(), centred, right]);
    let l = layout(db(), &t);
    assert_eq!(l.lines.len(), 3);
    assert!(l.lines[0].x0.abs() < 1e-9, "the first paragraph stays left");
    let mid = (l.lines[1].x0 + l.lines[1].x1) / 2.0;
    assert!((mid - 100.0).abs() < 1e-6, "the second is centred: {mid}");
    assert!((l.lines[2].x1 - 200.0).abs() < 1e-6, "the third is right-aligned");
    // Space before applies to the second paragraph only (leading 12 + 20).
    assert!((l.lines[1].baseline - l.lines[0].baseline - 32.0).abs() < 1e-9);
    assert!((l.lines[2].baseline - l.lines[1].baseline - 12.0).abs() < 1e-9);
    // Paragraph 0's style is `para` (what readers that predate per-paragraph styles see).
    assert_eq!(t.paras.len(), 3);
    assert_eq!(t.para_at(0), &t.para);
}

#[test]
fn non_rect_frame_narrows_lines() {
    // Triangle pointing up: lines get wider towards the bottom.
    let tri = PathData::from_bezpath(&{
        let mut p = BezPath::new();
        p.move_to((100.0, 0.0));
        p.line_to((200.0, 200.0));
        p.line_to((0.0, 200.0));
        p.close_path();
        p
    });
    let mut t = point(&LOREM.repeat(2), style(10.0));
    t.kind = TextKind::Area { frame: tri };
    let l = layout(db(), &t);
    assert!(l.lines.len() > 5);
    let w0 = l.lines[0].x1 - l.lines[0].x0;
    let wl = l.lines[l.lines.len() - 2].x1 - l.lines[l.lines.len() - 2].x0;
    assert!(w0 < wl, "{w0} {wl}");
    for line in &l.lines {
        let y = line.baseline - line.ascent;
        let half = y / 2.0; // half-width of the triangle at y
        assert!(line.x0 >= 100.0 - half - 1e-3 && line.x1 <= 100.0 + half + 1e-3, "{line:?}");
    }
}

#[test]
fn caret_mapping_round_trip() {
    let l = layout(db(), &point("Hi there\nnext", style(20.0)));
    let (top, bot) = caret_position(&l, 0);
    assert!(top.x.abs() < 1e-9 && top.y < 0.0 && bot.y > 0.0);
    let (end_top, _) = caret_position(&l, 8);
    assert!((end_top.x - l.lines[0].x1).abs() < 1e-6);
    for b in [0, 1, 3, 8, 9, 11, 13] {
        let (t, bo) = caret_position(&l, b);
        let mid = t.midpoint(bo);
        assert_eq!(hit_byte(&l, mid + Vec2::new(0.1, 0.0)), b, "byte {b}");
    }
    // Second line.
    let (t2, b2) = caret_position(&l, 10);
    assert!(t2.y > 0.0 && b2.y > 24.0);
    assert_eq!(hit_byte(&l, Point::new(1000.0, 24.0)), 13);
    assert_eq!(hit_byte(&l, Point::new(-50.0, -100.0)), 0);
}

/// Area type of 40 pt set with `leading`, tight enough that the bands of its lines overlap.
fn overlapping_lines(text: &str, leading: f64) -> TextLayout {
    let st = CharStyle { leading: Some(leading), ..style(40.0) };
    layout(db(), &area(text, st, Rect::new(0.0, 0.0, 400.0, 200.0), Justify::Left))
}

/// The top and the bottom of a line's band.
fn band(l: &LineInfo) -> (f64, f64) {
    (l.baseline - l.ascent, l.baseline + l.descent)
}

/// Where the bands of two lines overlap, a click on a letter goes to that letter's line, and one on
/// the blank canvas past the end of the shorter line above goes to that line's end.
#[test]
fn a_click_where_lines_overlap_goes_to_the_letter_under_it() {
    let l = overlapping_lines("H\nHHHHHH", 20.0);
    let below = l.glyphs.iter().find(|g| g.byte == 4).unwrap();
    let ink = below.outline.bounding_box();
    let (top, bottom) = (band(&l.lines[0]), band(&l.lines[1]));
    assert!(ink.x0 > l.lines[0].x1 && ink.y0 + 1.0 < top.1, "setup: past the first line's end, in its band");

    let blank = (bottom.0.max(top.0) + ink.y0) * 0.5;
    assert!(bottom.0 < blank && blank < ink.y0, "setup: in the second line's band, above its letters");
    assert_eq!(hit_byte(&l, Point::new(ink.center().x, blank)), 1, "past the end of the short line");

    let on_letters = ink.y0 + 1.0;
    assert_eq!(hit_byte(&l, Point::new(below.origin.x + below.advance * 0.25, on_letters)), 4, "on a letter of the second line");
    assert_eq!(hit_byte(&l, Point::new(below.origin.x + 0.01, on_letters)), 4, "in the gap before that letter");

    let first = l.glyphs[0].outline.bounding_box();
    assert!(on_letters < first.y1, "setup: the letters of both lines overlap");
    assert_eq!(hit_byte(&l, Point::new(l.glyphs[0].origin.x + l.glyphs[0].advance * 0.25, on_letters)), 0, "on letters of both lines");
}

/// Where lines overlap, a click on the space between two words, or on the spaces a line starts with,
/// goes to their line, not to the end of a shorter line above it.
#[test]
fn a_click_on_a_space_where_lines_overlap_stays_on_its_line() {
    for (text, at) in [("H\nHH HH", 4), ("H\n        HH", 8)] {
        let l = overlapping_lines(text, 20.0);
        let space = l.glyphs.iter().find(|g| g.byte == at).unwrap();
        let letter = l.glyphs.last().unwrap().outline.bounding_box();
        let p = Point::new(space.origin.x + space.advance * 0.25, letter.y0 + 1.0);
        assert!(space.outline.elements().is_empty() && p.x > l.lines[0].x1, "setup: a space past the first line's end");
        assert!(p.y < band(&l.lines[0]).1, "setup: in the first line's band");
        assert_eq!(hit_byte(&l, p), at, "{text:?}");
    }
}

/// Where a line of small letters that ends in a tall one overlaps the line above, a click under the
/// line above and over the small letters goes to the line above.
#[test]
fn a_tall_letter_takes_no_clicks_over_the_small_letters_of_its_line() {
    let st = |size| CharStyle { leading: Some(20.0), ..style(size) };
    let mut t = area("", st(40.0), Rect::new(0.0, 0.0, 400.0, 200.0), Justify::Left);
    t.runs = vec![TextRun::new("HHHHHH\n", st(40.0)), TextRun::new("HHHH", st(8.0)), TextRun::new("H", st(40.0))];
    let l = layout(db(), &t);
    let ink = |byte| l.glyphs.iter().find(|g| g.byte == byte).unwrap().outline.bounding_box();
    let tall = ink(11);
    // Each click is over the first letter above: in its first half, then in its second.
    for (byte, caret, what) in [(8, 0, "between small letters"), (10, 1, "beside the tall letter")] {
        let small = ink(byte);
        let p = Point::new(small.center().x, l.lines[0].baseline + 3.0);
        assert!(p.y < band(&l.lines[0]).1, "setup: in the first line's band, below its letters");
        assert!(tall.y0 < p.y && p.y < small.y0, "setup: above the small letters, at the tall letter's height");
        assert_eq!(hit_byte(&l, p), caret, "{what}");
    }
}

/// A letter raised by Baseline Shift into the bands of the lines above it takes the clicks on it.
#[test]
fn a_click_on_a_letter_raised_over_other_lines_goes_to_it() {
    let st = CharStyle { leading: Some(12.0), ..style(10.0) };
    let mut t = area("", st.clone(), Rect::new(0.0, 0.0, 400.0, 200.0), Justify::Left);
    t.runs = vec![TextRun::new("H\nH\nHHHH", st.clone()), TextRun::new("H", CharStyle { baseline_shift: 20.0, ..st })];
    let l = layout(db(), &t);
    let raised = l.glyphs.last().unwrap();
    let on = raised.outline.bounding_box().center();
    assert!(raised.byte == 8 && on.x > l.lines[0].x1 && on.y < band(&l.lines[2]).0, "setup: above the band of its line");
    let byte = hit_byte(&l, on);
    assert!([raised.byte, raised.byte + raised.len].contains(&byte), "beside the raised letter: {byte}");
}

/// A wide letter turned upright by Character Rotation, far taller than its line, takes the clicks
/// near its top and near its bottom.
#[test]
fn a_click_near_either_end_of_a_tall_turned_letter_goes_to_it() {
    let st = CharStyle { leading: Some(20.0), ..style(20.0) };
    let mut t = area("", st.clone(), Rect::new(0.0, 0.0, 400.0, 200.0), Justify::Left);
    let turned = CharStyle { h_scale: 1200.0, rotation: -90.0, ..st.clone() };
    t.runs = vec![TextRun::new("H\nH\nHH", st.clone()), TextRun::new("H", turned), TextRun::new("\nH", st)];
    let l = layout(db(), &t);
    let letter = l.glyphs.iter().find(|g| g.byte == 6).unwrap();
    let ink = letter.outline.bounding_box();
    assert!(ink.height() > 100.0 && ink.x0 > l.lines[0].x1, "setup: tall, past the ends of the other lines: {ink:?}");
    for y in [ink.y0 + 2.0, ink.y1 - 2.0] {
        let byte = hit_byte(&l, Point::new(ink.center().x, y));
        assert!([letter.byte, letter.byte + letter.len].contains(&byte), "at {y}: {byte}");
    }
}

/// Where lines overlap, the stroke painted above a letter counts as the letter.
#[test]
fn a_click_on_a_stroke_where_lines_overlap_goes_to_its_letter() {
    use vectorcraft_doc::color::{Color, Paint};
    let black = Paint::solid(Color::BLACK);
    let st = CharStyle { leading: Some(20.0), stroke: black, stroke_width: 6.0, ..style(40.0) };
    let mut t = area("H\nHHHHHH", st, Rect::new(0.0, 0.0, 400.0, 200.0), Justify::Left);
    let l = layout(db(), &t);
    let letter = l.glyphs.iter().find(|g| g.byte == 4).unwrap();
    let p = Point::new(letter.origin.x + letter.advance * 0.25, letter.outline.bounding_box().y0 - 2.0);
    assert!(p.x > l.lines[0].x1 && p.y > band(&l.lines[1]).0, "setup: past the first line's end, in both bands");
    assert_eq!(hit_byte_of(&t, &l, p), 4, "on the stroke");
    t.runs[0].style.stroke = Paint::None;
    assert_eq!(hit_byte_of(&t, &l, p), 1, "without a stroke, past the end of the short line");
}

/// A click on an empty line between two lines of type goes to the empty line, though the band of the
/// line below reaches there, down to the letters of that line.
#[test]
fn a_click_on_an_empty_line_goes_to_it_down_to_the_letters_below() {
    let l = overlapping_lines("HHHH\n\nHHHH", 30.0);
    let below = l.glyphs.iter().find(|g| g.byte == 7).unwrap();
    let ink = below.outline.bounding_box();
    let from = band(&l.lines[0]).1.max(band(&l.lines[2]).0);
    assert!(from < ink.y0 && ink.y0 + 1.0 < band(&l.lines[1]).1, "setup: the empty line's band meets the letters below");
    let x = below.origin.x + below.advance * 0.25;
    assert_eq!(hit_byte(&l, Point::new(x, (from + ink.y0) * 0.5)), 5, "on the empty line");
    assert_eq!(hit_byte(&l, Point::new(x, ink.y0 + 1.0)), 7, "on a letter below it");
}

#[test]
fn opposite_text_directions_have_two_caret_positions_at_their_boundary() {
    let text = "abc שלום";
    let lay = layout(db(), &point(text, style(20.0)));
    let boundary = text.find('ש').unwrap();
    let (primary, _) = caret_position(&lay, boundary);
    let (alternate_top, alternate_bottom, rtl) = alternate_caret_position(&lay, boundary).expect("two different edges");
    assert!(rtl);
    let space = lay.glyphs.iter().find(|g| g.len > 0 && g.byte + g.len == boundary).expect("preceding space");
    let next = lay.glyphs.iter().find(|g| g.len > 0 && g.byte == boundary).expect("following Hebrew glyph");
    assert!((alternate_top.x - (space.origin.x + space.advance)).abs() < 1e-6, "preceding trailing edge");
    assert!((primary.x - (next.origin.x + next.advance)).abs() < 1e-6, "following leading edge");
    assert!((primary.x - alternate_top.x).abs() > 1.0);
    assert_eq!(alternate_top.x, alternate_bottom.x);
    assert!(alternate_top.y < alternate_bottom.y);
    assert!(alternate_caret_position(&lay, boundary + 'ש'.len_utf8()).is_none(), "within the RTL run");
    assert!(alternate_caret_position(&lay, 1).is_none(), "within the LTR run");
    assert!(alternate_caret_position(&lay, 0).is_none());
    assert!(alternate_caret_position(&lay, text.len()).is_none());
}

#[test]
fn caret_inside_ligature_and_empty_text() {
    let l = layout(db(), &point("fi", serif(20.0)));
    let (a, _) = caret_position(&l, 1);
    let g = &l.glyphs[0];
    assert!((a.x - g.advance / 2.0).abs() < 1e-6);
    let e = layout(db(), &point("", style(20.0)));
    assert_eq!(e.lines.len(), 1);
    let (t, b) = caret_position(&e, 0);
    assert!(t.y < 0.0 && b.y > 0.0);
}

#[test]
fn on_path_placement() {
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((500.0, 50.0));
    let mut t = point("Path", style(20.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.1, end: None };
    let l = layout(db(), &t);
    assert!(l.on_path && !l.overflow);
    assert_eq!(l.glyphs.len(), 4);
    assert!((l.glyphs[0].origin.x - 50.0).abs() < 1e-6);
    for g in &l.glyphs {
        assert!((g.origin.y - 50.0).abs() < 1e-6 && g.angle.abs() < 1e-6);
    }
    // Vertical path downward: glyphs rotated 90°.
    let mut v = BezPath::new();
    v.move_to((0.0, 0.0));
    v.line_to((0.0, 300.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&v), start: 0.0, end: None };
    let l = layout(db(), &t);
    for g in &l.glyphs {
        assert!((g.angle - std::f64::consts::FRAC_PI_2).abs() < 1e-3);
        assert!(g.origin.x.abs() < 1e-6);
    }
    let (top, bot) = caret_position(&l, 0);
    assert!(top.x > 0.0 && bot.x < 0.0, "caret perpendicular to path: {top:?} {bot:?}");
    let mid = l.glyphs[1].origin + Vec2::new(0.0, 0.2);
    assert_eq!(hit_byte(&l, mid), 1);
}

/// Type on an open path that starts before the path's start draws only the glyphs whose middle is
/// on the path; the others stay in the layout, drawing nothing. On a closed path a start below 0 is
/// the path's start, as before.
#[test]
fn on_path_open_start_before_the_path_hides_the_glyphs_before_it() {
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((500.0, 50.0));
    let mut t = point("MMMM", style(20.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let whole = layout(db(), &t);
    let adv = whole.glyphs[0].advance;
    assert!(adv > 1.0 && whole.glyphs.iter().all(|g| !g.outline.elements().is_empty()));
    // 2.4 glyphs before the start: the first two are before it, and the third's middle is just past
    // the path's start, so it is drawn.
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: -2.4 * adv / 500.0, end: None };
    let l = layout(db(), &t);
    assert!(l.on_path && !l.overflow);
    assert_eq!(l.glyphs.len(), 4);
    let drawn: Vec<bool> = l.glyphs.iter().map(|g| !g.outline.elements().is_empty()).collect();
    assert_eq!(drawn, [false, false, true, true]);
    assert_eq!(l.glyphs.iter().map(|g| g.off_path).collect::<Vec<_>>(), [true, true, false, false]);
    assert!(l.glyphs[..2].iter().all(|g| g.carets.iter().all(|c| c.1 == 0.0) && g.advance == 0.0 && g.width == 0.0));
    assert!(whole.glyphs.iter().all(|g| !g.off_path));
    // Type that starts on the path keeps drawing every glyph, even where negative tracking steps
    // its glyphs back before the path's start.
    let mut packed = t.clone();
    packed.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    packed.runs[0].style.tracking = -1000.0;
    let p = layout(db(), &packed);
    assert!(p.glyphs.len() == 4 && p.glyphs.iter().all(|g| !g.off_path && !g.outline.elements().is_empty()));
    assert!((l.glyphs[2].origin.x + 0.4 * adv).abs() < 1e-6, "{:?}", l.glyphs[2].origin);
    assert!((l.glyphs[3].origin.x - 0.6 * adv).abs() < 1e-6, "{:?}", l.glyphs[3].origin);
    assert_eq!(l.lines[0].end, 4);
    // A click at the path's start goes before the first drawn character, not into a hidden one, and
    // the caret in the hidden characters stands at the path's start.
    assert_eq!(hit_byte(&l, Point::new(0.0, 50.0)), 2);
    for b in [0, 1] {
        let (top, bottom) = caret_position(&l, b);
        assert!(top.x.abs() < 1e-6 && bottom.x.abs() < 1e-6, "{b}: {top:?} {bottom:?}");
    }
    // An All Caps ß is two glyphs. With the first before the path's start, a click is measured
    // against the drawn one: just past its middle, the caret goes after the character.
    let mut caps = point("ße", style(20.0));
    caps.runs[0].style.all_caps = true;
    caps.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let s = layout(db(), &caps).glyphs[0].advance;
    caps.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: -1.2 * s / 500.0, end: None };
    let c = layout(db(), &caps);
    assert!(c.glyphs[0].byte == 0 && c.glyphs[1].byte == 0 && c.glyphs[0].off_path && !c.glyphs[1].off_path);
    let mid = c.glyphs[1].origin.x + c.glyphs[1].advance / 2.0;
    assert_eq!(hit_byte(&c, Point::new(mid + 0.05 * s, 50.0)), 2);
    assert_eq!(hit_byte(&c, Point::new(mid - 0.05 * s, 50.0)), 0);
    // With Align to Path, the hidden characters' caret is moved off the path as the drawn ones are.
    let mut aligned = t.clone();
    aligned.path_align = vectorcraft_doc::PathAlign::Ascender;
    let a = layout(db(), &aligned);
    let rise = a.glyphs[2].origin.y - 50.0;
    assert!(rise.abs() > 1.0, "{rise}");
    for g in &a.glyphs[..2] {
        assert!(g.off_path && g.origin.x.abs() < 1e-6 && (g.origin.y - 50.0 - rise).abs() < 1e-6, "{:?}", g.origin);
    }
    // The whole text before the path: nothing is drawn, and nothing overflows.
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: -0.9, end: None };
    let l = layout(db(), &t);
    assert!(!l.overflow && l.glyphs.len() == 4 && l.glyphs.iter().all(|g| g.outline.elements().is_empty()));
    // A closed path starts the text at the path's start.
    let mut square = BezPath::new();
    square.move_to((0.0, 0.0));
    square.line_to((200.0, 0.0));
    square.line_to((200.0, 200.0));
    square.line_to((0.0, 200.0));
    square.close_path();
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&square), start: -0.1, end: None };
    let l = layout(db(), &t);
    assert!(l.glyphs.iter().all(|g| !g.outline.elements().is_empty()));
    assert!(l.glyphs[0].origin.x.abs() < 1e-6 && l.glyphs[0].origin.y.abs() < 1e-6, "{:?}", l.glyphs[0].origin);
}

#[test]
fn on_path_effects_orient_glyphs() {
    use vectorcraft_doc::PathEffect;
    let mut diag = BezPath::new();
    diag.move_to((0.0, 0.0));
    diag.line_to((400.0, 400.0));
    let mut t = point("H", style(40.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&diag), start: 0.1, end: None };
    let bbox = |t: &TextObject| layout(db(), t).glyphs[0].outline.bounding_box();
    let rainbow = bbox(&t);
    t.path_effect = PathEffect::StairStep;
    let stair = bbox(&t);
    // Unrotated: as tall as the cap height, narrower than the rotated glyph's box.
    assert!(stair.height() < rainbow.height() && stair.height() > 20.0, "{stair:?} {rainbow:?}");
    t.path_effect = PathEffect::Skew;
    let skew = bbox(&t);
    // Vertical stems stay vertical: the box spans the cap height plus the slant of the baseline.
    assert!(skew.height() > stair.height() && skew.width() < rainbow.width() + 1e-6, "{skew:?}");
    // Gravity on a circle: glyphs point away from the centre (same as Rainbow on a circle).
    let circle = kurbo::Circle::new((0.0, 0.0), 100.0).to_path(0.1);
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&circle), start: 0.0, end: None };
    t.path_effect = PathEffect::Rainbow;
    let a = layout(db(), &t).glyphs[0].outline.bounding_box();
    t.path_effect = PathEffect::Gravity;
    let b = layout(db(), &t).glyphs[0].outline.bounding_box();
    assert!((a.center() - b.center()).hypot() < 2.0, "{a:?} {b:?}");
    assert_eq!(PathEffect::parse("3D Ribbon"), Some(PathEffect::Ribbon3d));
    assert_eq!(PathEffect::parse("stair step"), Some(PathEffect::StairStep));
}

/// Type on a straight path from (0, 50) to (500, 50), one run per style: how far each glyph's
/// baseline lies below the path under each Align to Path option, or with `ink` the middle of its
/// drawn outline.
fn path_align_drops(db: &FontDb, styles: &[CharStyle], vertical: bool, ink: bool) -> Vec<(vectorcraft_doc::PathAlign, Vec<f64>)> {
    use vectorcraft_doc::PathAlign;
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((500.0, 50.0));
    let mut t = point("", style(12.0));
    t.runs = styles.iter().map(|st| TextRun::new("x", st.clone())).collect();
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    t.vertical = vertical;
    [PathAlign::Baseline, PathAlign::Ascender, PathAlign::Center, PathAlign::Descender]
        .into_iter()
        .map(|align| {
            t.path_align = align;
            let drop = |g: &PositionedGlyph| {
                let b = g.outline.bounding_box();
                if ink { (b.y0 + b.y1) * 0.5 - 50.0 } else { g.origin.y - 50.0 }
            };
            (align, layout(db, &t).glyphs.iter().map(drop).collect())
        })
        .collect()
}

/// Align to Path moves each glyph's baseline off the path by its own face, size and vertical
/// scale: Ascender by the top of an em box centered on the cap height, Center by half the height
/// of the top of the H in whole thousandths of an em, Descender up by the bottom of the font's
/// bounding box. Without an OS/2 cap height, the em box is centered on the lower of the tops of H
/// and O; without an H, Center takes half the OS/2 cap height. A face with no cap height and no H
/// or O takes an em box from 0.12 em below the baseline to 0.88 em above it and, with a bounding
/// box above the baseline, its descent. Leading and horizontal scale do not count.
#[test]
fn on_path_align_runs_each_glyph_by_its_own_metrics() {
    use crate::test_fonts::{PATH_ALIGN_BARE_FAMILY, PATH_ALIGN_CAPITAL_FAMILY, PATH_ALIGN_LOWER_FAMILY, PATH_ALIGN_ROMAN_FAMILY, path_align_font};
    use vectorcraft_doc::PathAlign;
    let db = FontDb::with_font_dirs(vec![]);
    for family in [PATH_ALIGN_ROMAN_FAMILY, PATH_ALIGN_BARE_FAMILY, PATH_ALIGN_LOWER_FAMILY, PATH_ALIGN_CAPITAL_FAMILY] {
        db.add_font(path_align_font(family).unwrap());
    }
    let bare = db.face(PATH_ALIGN_BARE_FAMILY, "Regular").unwrap();
    let bare_descent = bare.vertical_metrics().1 / bare.units_per_em();
    let st = |family: &str, size: f64| CharStyle { font_family: family.into(), ..style(size) };
    let styles = [
        st(PATH_ALIGN_ROMAN_FAMILY, 20.0),
        st(PATH_ALIGN_ROMAN_FAMILY, 40.0),
        CharStyle { v_scale: 200.0, ..st(PATH_ALIGN_ROMAN_FAMILY, 20.0) },
        CharStyle { h_scale: 200.0, leading: Some(90.0), ..st(PATH_ALIGN_ROMAN_FAMILY, 20.0) },
        st(PATH_ALIGN_BARE_FAMILY, 20.0),
        st(PATH_ALIGN_LOWER_FAMILY, 20.0),
        st(PATH_ALIGN_CAPITAL_FAMILY, 20.0),
    ];
    // Per em: the cap height is 0.66 em, the H 0.656 em tall, the bounding box's bottom -0.295 em;
    // the lower face's H is 0.668 em tall and its O 0.656 em; the capital face's em box runs from
    // its `BASE` table's `ideo` at -0.15 em.
    for (align, drops) in path_align_drops(&db, &styles, false, false) {
        let (roman, bare, lower, capital) = match align {
            PathAlign::Baseline => (0.0, 0.0, 0.0, 0.0),
            PathAlign::Ascender => ((0.66 + 1.0) / 2.0, 0.88, (0.656 + 1.0) / 2.0, 0.85),
            PathAlign::Center => (0.328, 0.38, 0.334, 0.33),
            PathAlign::Descender => (-0.295, -bare_descent, -0.295, -0.295),
        };
        let want = [roman * 20.0, roman * 40.0, roman * 40.0, roman * 20.0, bare * 20.0, lower * 20.0, capital * 20.0];
        assert!(drops.len() == 7 && drops.iter().zip(want).all(|(d, w)| (d - w).abs() < 1e-6), "{align:?}: {drops:?}, want {want:?}");
    }
}

/// The em box whose top Ascender runs along the path, by the kind of face: a `BASE` table's
/// ideographic baseline, unless its roman baseline lies below it; in a face with a Chinese,
/// Japanese or Korean code page, a typographic box that holds the ink of 永 and is one em tall or
/// leaves margins within 197/65,536 em of each other, else a ┼ one em tall, else an em box
/// centered on the ink of 永; else 0.88 em. Center measures the H, not the OS/2 cap height (0.7 em
/// in the heights face).
#[test]
fn on_path_align_finds_the_em_box_of_each_kind_of_face() {
    use crate::test_fonts::{
        HEIGHT_FAMILY, PATH_ALIGN_BASE_FAMILY, PATH_ALIGN_CROSS_FAMILY, PATH_ALIGN_DAMAGED_FAMILY, PATH_ALIGN_HHEA_FAMILY,
        PATH_ALIGN_IDEOGRAPH_FAMILY, PATH_ALIGN_MARGINS_FAMILY, PATH_ALIGN_NONE_FAMILY, PATH_ALIGN_TYPO_FAMILY, PATH_ALIGN_UNEVEN_FAMILY,
        height_font, path_align_font,
    };
    use vectorcraft_doc::PathAlign;
    let db = FontDb::with_font_dirs(vec![]);
    let families = [
        PATH_ALIGN_BASE_FAMILY,
        PATH_ALIGN_IDEOGRAPH_FAMILY,
        PATH_ALIGN_CROSS_FAMILY,
        PATH_ALIGN_TYPO_FAMILY,
        PATH_ALIGN_HHEA_FAMILY,
        PATH_ALIGN_NONE_FAMILY,
        PATH_ALIGN_MARGINS_FAMILY,
        PATH_ALIGN_UNEVEN_FAMILY,
        PATH_ALIGN_DAMAGED_FAMILY,
    ];
    for family in families {
        db.add_font(path_align_font(family).unwrap());
    }
    db.add_font(height_font(true).unwrap());
    let styles: Vec<CharStyle> = families.iter().chain([&HEIGHT_FAMILY]).map(|f| CharStyle { font_family: (*f).into(), ..style(10.0) }).collect();
    let drops = path_align_drops(&db, &styles, false, false);
    let of = |align: PathAlign| drops.iter().find(|(a, _)| *a == align).map(|(_, d)| d.clone()).unwrap();
    // BASE -150 + one em; Japanese: the ⌠'s ink -51 to 949 centered, the | from -250 to 750, the
    // typographic box -100 to 900, the `hhea` box -100 to 900 under an empty typographic box,
    // nothing, the typographic box -101 to 1,002 (margins 3/1,000 em apart), the ink centered
    // under a box -101 to 1,003 (4/1,000 em apart); a damaged BASE table's face by its cap height
    // 660; the heights face's BASE `idtp` 880.
    let want = [0.85, 0.949, 0.75, 0.9, 0.9, 0.88, 1.002, 0.949, 0.83, 0.88].map(|em| em * 10.0);
    let ascender = of(PathAlign::Ascender);
    assert!(ascender.len() == 10 && ascender.iter().zip(want).all(|(d, w)| (d - w).abs() < 1e-6), "{ascender:?}, want {want:?}");
    let center = of(PathAlign::Center);
    assert!((center[9] - 3.28).abs() < 1e-6, "{center:?}");
}

/// A variable font's instance takes its em box from the typographic box its `MVAR` table varies:
/// from -100 to 900 in Regular, from 0 to 1,000 in Bold.
#[test]
fn on_path_align_takes_a_variable_font_instances_em_box() {
    use crate::test_fonts::{PATH_ALIGN_VARIABLE_FAMILY, path_align_font};
    use vectorcraft_doc::PathAlign;
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(path_align_font(PATH_ALIGN_VARIABLE_FAMILY).unwrap());
    let st = |font_style: &str| CharStyle { font_family: PATH_ALIGN_VARIABLE_FAMILY.into(), font_style: font_style.into(), ..style(10.0) };
    let drops = path_align_drops(&db, &[st("Regular"), st("Bold")], false, false);
    let ascender = drops.iter().find(|(a, _)| *a == PathAlign::Ascender).map(|(_, d)| d.clone()).unwrap();
    assert!(ascender.len() == 2 && (ascender[0] - 9.0).abs() < 1e-6 && (ascender[1] - 10.0).abs() < 1e-6, "{ascender:?}");
}

/// A variable font's instance takes its Windows character cell from the `usWinAscent` and
/// `usWinDescent` its `MVAR` table varies: 200 units taller in Bold, 120 above the baseline and
/// 80 below it.
#[test]
fn win_cell_height_takes_a_variable_font_instances_mvar() {
    use crate::test_fonts::{PATH_ALIGN_VARIABLE_FAMILY, path_align_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(path_align_font(PATH_ALIGN_VARIABLE_FAMILY).unwrap());
    let st = |font_style: &str| CharStyle { font_family: PATH_ALIGN_VARIABLE_FAMILY.into(), font_style: font_style.into(), ..style(10.0) };
    let cell = |font_style: &str| db.style_face(&st(font_style)).and_then(|f| f.win_cell_height()).unwrap();
    let (regular, bold) = (cell("Regular"), cell("Bold"));
    assert!((bold - regular - 200.0).abs() < 1e-6, "Regular {regular}, Bold {bold}");
    let split = |font_style: &str| db.style_face(&st(font_style)).and_then(|f| f.win_ascent_descent()).unwrap();
    let ((ra, rd), (ba, bd)) = (split("Regular"), split("Bold"));
    assert!((ba - ra - 120.0).abs() < 1e-6 && (bd - rd - 80.0).abs() < 1e-6, "Regular {ra}/{rd}, Bold {ba}/{bd}");
    assert!((ra + rd - regular).abs() < 1e-6);
}

/// In vertical type, Align to Path moves the glyphs half an em, with their horizontal scale and not
/// their vertical scale, for Ascender and Descender, and leaves them on the path for Center: their
/// baselines and their drawn outlines both.
#[test]
fn on_path_align_in_vertical_type_moves_half_an_em() {
    use crate::test_fonts::{PATH_ALIGN_ROMAN_FAMILY, path_align_font};
    use vectorcraft_doc::PathAlign;
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(path_align_font(PATH_ALIGN_ROMAN_FAMILY).unwrap());
    let st = CharStyle { font_family: PATH_ALIGN_ROMAN_FAMILY.into(), ..style(20.0) };
    let styles = [st.clone(), CharStyle { h_scale: 200.0, ..st.clone() }, CharStyle { v_scale: 200.0, ..st }];
    for ink in [false, true] {
        let baseline = path_align_drops(&db, &styles, true, ink).first().map(|(_, d)| d.clone()).unwrap();
        for (align, drops) in path_align_drops(&db, &styles, true, ink) {
            let half = match align {
                PathAlign::Ascender => 10.0,
                PathAlign::Descender => -10.0,
                _ => 0.0,
            };
            let want = [half, half * 2.0, half];
            let moved: Vec<f64> = drops.iter().zip(&baseline).map(|(d, b)| d - b).collect();
            assert!(moved.len() == 3 && moved.iter().zip(want).all(|(m, w)| (m - w).abs() < 1e-6), "{align:?}, ink {ink}: {moved:?}, want {want:?}");
        }
    }
}

#[test]
fn on_path_circle_and_overflow() {
    let circle = kurbo::Circle::new((0.0, 0.0), 100.0).to_path(0.1);
    let mut t = point("Around the circle", style(14.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&circle), start: 0.0, end: None };
    let l = layout(db(), &t);
    assert!(!l.overflow);
    for g in &l.glyphs {
        let r = g.origin.to_vec2().hypot();
        assert!((r - 100.0).abs() < 2.0, "{r}");
    }
    let mut short = BezPath::new();
    short.move_to((0.0, 0.0));
    short.line_to((30.0, 0.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&short), start: 0.0, end: None };
    let l = layout(db(), &t);
    assert!(l.overflow && l.glyphs.len() < t.plain_text().len());
}

/// Type on a curve with Spacing, aligned right or centered, is placed by what its glyphs take where
/// it ends up, which differs from what they take at the start bracket: text that fits shows whole.
#[test]
fn on_path_aligned_spaced_text_that_fits_shows_whole() {
    let circle = PathData::from_bezpath(&kurbo::Circle::new((0.0, 0.0), 200.0).to_path(0.1));
    for text in ["Hi", "Around"] {
        for justify in [Justify::Right, Justify::Center] {
            for spacing in [20.0, -20.0] {
                for (start, end) in [(0.0, Some(0.05)), (0.3, Some(0.4)), (0.0, None)] {
                    let mut t = point(text, style(12.0));
                    t.para.justify = justify;
                    t.path_spacing = spacing;
                    t.kind = TextKind::OnPath { path: circle.clone(), start, end };
                    let l = layout(db(), &t);
                    let case = format!("{text} {justify:?} {spacing} {start} {end:?}");
                    assert!(!l.overflow, "{case}");
                    assert_eq!(l.glyphs.len(), text.len(), "{case}");
                }
            }
        }
    }
}

#[test]
fn fallback_font_per_character() {
    let primary = db().face("Source Sans 3", "Regular").unwrap();
    // Find a character the primary lacks but another bundled font has.
    let c = ['\u{2500}', '\u{2192}', '\u{25B6}', '\u{2588}', '\u{21E5}', '\u{2318}']
        .into_iter()
        .find(|&c| !primary.covers(c) && db().fallback_for(c, primary.id()).is_some())
        .expect("some symbol only covered by a non-primary bundled font");
    let text = format!("a{c}b");
    let l = layout(db(), &point(&text, style(12.0)));
    assert_eq!(l.glyphs.len(), 3);
    assert_eq!(l.glyphs[0].font_id, primary.id());
    assert_ne!(l.glyphs[1].font_id, primary.id());
    assert!(!l.glyphs[1].outline.elements().is_empty());
    assert_eq!(l.glyphs[2].font_id, primary.id());
}

/// Characters drawn from a fallback face keep the weight and slant asked for (#2491): bold text
/// takes a bold face of the fallback family when it has one.
#[test]
fn fallback_glyphs_keep_the_weight_of_the_text() {
    let primary = db().face("Source Sans 3", "Bold").unwrap();
    let regular = db().face("Source Sans 3", "Regular").unwrap();
    let c = ['\u{2500}', '\u{2192}', '\u{25B6}', '\u{2588}', '\u{21E5}', '\u{2318}']
        .into_iter()
        .find(|&c| {
            !primary.covers(c)
                && db()
                    .fallback_for(c, regular.id())
                    .is_some_and(|f| db().fallback_for_style(c, regular.id(), 700.0, false).is_some_and(|b| b.weight > f.weight))
        })
        .expect("some symbol covered by a family of the bundled fonts with more than one weight");
    let mut st = style(12.0);
    st.font_style = "Bold".into();
    let l = layout(db(), &point(&format!("a{c}b"), st));
    assert_eq!(l.glyphs[0].font_id, primary.id());
    let drawn = db().face_by_id(l.glyphs[1].font_id).unwrap();
    assert!(drawn.weight >= 600.0, "{} {} for a bold run", drawn.family, drawn.style);
}

/// A missing family's Bold Italic is drawn bold when the fallback family has Bold and Italic but no
/// Bold Italic, not as plain Italic (#2491).
#[test]
fn bold_italic_of_a_missing_family_keeps_the_bold() {
    let face = db().face("No Such Family", "Bold Italic").unwrap();
    assert_eq!(face.family, FALLBACK_FAMILY);
    assert!(face.weight >= 600.0, "{} {}", face.family, face.style);
    let italic = db().face("No Such Family", "Italic").unwrap();
    assert!(italic.italic && italic.weight < 600.0);
}

/// A space the primary font doesn't map goes to the fallback face like any other character
/// (#1844): an ideographic space in a face without U+3000 keeps its em, so an indent made with it
/// isn't lost. A tab, which the layout handles itself, stays with the primary face. Needs a bundled
/// face with U+3000 and あ (craft-fonts; skipped without it).
#[test]
fn whitespace_the_primary_font_lacks_takes_the_fallback_face() {
    let primary = db().face("Source Sans 3", "Regular").unwrap();
    assert!(!primary.covers('\u{3000}'));
    if ['\u{3000}', 'あ'].iter().any(|&c| db().fallback_for(c, primary.id()).is_none()) {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
        return;
    }
    let l = layout(db(), &point("あ\u{3000}あ", style(20.0)));
    let width: f64 = l.glyphs.iter().map(|g| g.advance).sum();
    assert!((width - 60.0).abs() < 0.01, "あ　あ sets at 3 em: {:?}", l.glyphs.iter().map(|g| g.advance).collect::<Vec<_>>());
    assert_ne!(l.glyphs[1].font_id, primary.id());
    let l = layout(db(), &point("a\tb", style(20.0)));
    assert_eq!(l.glyphs.len(), 3, "{:?}", l.glyphs);
    assert!(l.glyphs.iter().all(|g| g.font_id == primary.id()));
}

#[test]
fn multiple_runs_and_styles() {
    let mut t = point("", style(10.0));
    t.runs = vec![
        TextRun { text: "Big".into(), style: style(40.0), inline: None },
        TextRun { text: "small".into(), style: CharStyle { font_family: "Inter".into(), ..style(10.0) }, inline: None },
    ];
    let l = layout(db(), &t);
    assert_eq!(l.glyphs.len(), 8);
    assert_eq!(l.glyphs[3].run, 1);
    assert!(l.lines[0].ascent > 30.0);
    assert_ne!(l.glyphs[0].font_id, l.glyphs[3].font_id);
}

/// Each run's glyphs are set in its own style's face, and each empty paragraph's line takes the
/// ascent and descent of its own style's face: families mixed in a paragraph, a missing family that
/// falls back, a style the family does not have, and a change of family in the middle of a
/// paragraph.
#[test]
fn each_run_and_paragraph_takes_its_own_face() {
    let styles = [
        serif(30.0),
        CharStyle { font_family: "No Such Family".into(), font_style: "Bold".into(), ..style(10.0) },
        CharStyle { font_family: "Inter".into(), font_style: "Bold Italic".into(), ..style(20.0) },
        CharStyle { font_family: "JetBrains Mono".into(), ..style(14.0) },
        style(16.0),
    ];
    let run = |text: &str, i: usize| TextRun::new(text, styles[i].clone());
    let mut t = point("", style(10.0));
    t.runs = vec![run("Ab", 0), run("cd\n", 1), run("\n", 2), run("\n", 3), run("xy", 1), run("zw", 4), run("Qr", 2)];
    let l = layout(db(), &t);
    let faces: Vec<_> = styles.iter().map(|st| db().style_face(st).unwrap()).collect();
    let face_of_run = [0, 1, 2, 3, 1, 4, 2];
    let text = t.plain_text();
    let drawn: Vec<_> = l.glyphs.iter().filter(|g| text.get(g.byte..).is_some_and(|s| s.starts_with(char::is_alphabetic))).collect();
    assert_eq!(drawn.len(), 10);
    for g in drawn {
        assert_eq!(g.font_id, faces[face_of_run[g.run]].id(), "run {}", g.run);
    }
    assert_eq!(l.lines.len(), 4);
    for (line, i) in [(1, 2), (2, 3)] {
        let (face, size) = (&faces[i], styles[i].size);
        let (ascent, descent) = (face.ascent * size / face.upem, face.descent * size / face.upem);
        assert!((l.lines[line].ascent - ascent).abs() < 1e-9, "line {line}: {} versus {ascent}", l.lines[line].ascent);
        assert!((l.lines[line].descent - descent).abs() < 1e-9, "line {line}: {} versus {descent}", l.lines[line].descent);
    }
    assert_ne!(faces[2].id(), faces[3].id());
}

/// Faces kept per run lay text out exactly as looking each face up again at every use does
/// ([`crate::layout::layout_faces_per_call`]): the same glyphs, positions, bounds and baselines,
/// with mixed families, a missing family that falls back, Bold and Italic asked of families
/// without those styles (their closest style stands in), and families that change in the middle of
/// a paragraph, in point, vertical, area and path type.
#[test]
fn faces_kept_per_run_lay_out_as_faces_looked_up_at_each_use() {
    let styles = [
        serif(24.0),
        CharStyle { font_family: "No Such Family".into(), ..style(12.0) },
        CharStyle { font_family: "Source Serif 4".into(), font_style: "Bold".into(), ..style(18.0) },
        CharStyle { font_family: "Inter".into(), font_style: "Italic".into(), ..style(20.0) },
        CharStyle { font_family: "JetBrains Mono".into(), font_style: "Bold Italic".into(), ..style(14.0) },
        style(16.0),
    ];
    let matched = [(1, FontMatch::Missing), (2, FontMatch::Style), (3, FontMatch::Style), (4, FontMatch::Style)];
    for (i, m) in matched {
        let st = &styles[i];
        assert_eq!(db().resolve(&st.font_family, &st.font_style).map(|(_, m)| m), Some(m), "{} {}", st.font_family, st.font_style);
    }
    let style_of_run = [0, 1, 2, 3, 4, 2, 4, 5, 3, 1];
    let texts = ["Ab ", "cd ef\n", "\n", "gh ", "ij", " kl\n", "\n", "mn ", "op ", "qr"];
    let runs: Vec<_> = texts.into_iter().zip(style_of_run).map(|(text, i)| TextRun::new(text, styles[i].clone())).collect();
    let mut horizontal = point("", style(10.0));
    horizontal.runs = runs;
    let mut vertical = horizontal.clone();
    vertical.vertical = true;
    let mut wrapped = area("", style(10.0), Rect::new(0.0, 0.0, 60.0, 400.0), Justify::Left);
    wrapped.runs = horizontal.runs.clone();
    let mut on_path = horizontal.clone();
    let path = kurbo::Line::new((0.0, 0.0), (400.0, 60.0)).to_path(0.1);
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&path), start: 0.0, end: None };
    let mut empty_path = on_path.clone();
    empty_path.runs = vec![TextRun::new("", styles[1].clone())];
    let glyph = |g: &PositionedGlyph| {
        let b = g.outline.bounding_box();
        (g.font_id, g.gid, g.run, g.byte, g.line, [g.origin.x, g.origin.y, g.advance, g.width, b.x0, b.y0, b.x1, b.y1], g.xf.as_coeffs())
    };
    let line = |l: &LineInfo| [l.baseline, l.first_baseline, l.ascent, l.descent, l.x0, l.x1];
    for (name, t) in [("point", &horizontal), ("vertical", &vertical), ("area", &wrapped), ("path", &on_path), ("empty path", &empty_path)] {
        let kept = layout(db(), t);
        let looked_up = crate::layout::layout_faces_per_call(db(), t);
        assert_eq!(kept.glyphs.iter().map(glyph).collect::<Vec<_>>(), looked_up.glyphs.iter().map(glyph).collect::<Vec<_>>(), "{name}: glyphs");
        assert_eq!(kept.lines.iter().map(line).collect::<Vec<_>>(), looked_up.lines.iter().map(line).collect::<Vec<_>>(), "{name}: lines");
        assert_eq!(kept.bounds, looked_up.bounds, "{name}: bounds");
        assert_eq!(kept.line_xf, looked_up.line_xf, "{name}: line transform");
        assert_eq!(kept.overflow, looked_up.overflow, "{name}: overflow");
    }
    // The stand-in faces set the glyphs of the runs that ask for a missing family or style.
    let l = layout(db(), &horizontal);
    let text = horizontal.plain_text();
    let drawn: Vec<_> = l.glyphs.iter().filter(|g| text.get(g.byte..).is_some_and(|s| s.starts_with(char::is_alphabetic))).collect();
    assert_eq!(drawn.len(), 18);
    for g in drawn {
        assert_eq!(Some(g.font_id), db().style_face(&styles[style_of_run[g.run]]).map(|f| f.id()), "run {}", g.run);
    }
    assert_eq!(l.lines.len(), 5);
}

#[test]
fn many_paragraphs_of_their_own_runs_lay_out_in_linear_time() {
    // 20,000 one-letter paragraphs, each a run of its own: every paragraph looking through every
    // run would be 400 million steps.
    let n = 20_000;
    let mut t = point("", style(10.0));
    t.runs = (0..n).map(|i| TextRun { text: "a\n".into(), style: style(if i % 2 == 0 { 10.0 } else { 11.0 }), inline: None }).collect();
    let before = crate::layout::paragraph_runs_read();
    let l = layout(db(), &t);
    let read = crate::layout::paragraph_runs_read() - before;
    assert!(read <= 4 * n, "{read} runs read for {n} paragraphs");
    assert!(l.glyphs.iter().any(|g| g.run == n - 1));
}

/// Laying out twice the text takes about twice the steps (shaping, line breaking, composing), not
/// four times: the work grows with the text, not with its square, and stays at a few dozen steps a
/// character ([`MAX_LAYOUT_STEPS_PER_CHAR`]).
#[test]
fn layout_work_grows_in_proportion_to_the_text() {
    let work = |chars: usize| {
        let text: String = LOREM.chars().cycle().take(chars).collect();
        let t = area(&text, style(12.0), Rect::new(0.0, 0.0, 300.0, 2000.0), Justify::JustifyLeft);
        let before = crate::layout::layout_work();
        let l = layout(db(), &t);
        assert_eq!(l.glyphs.len(), chars);
        assert!(!l.overflow);
        crate::layout::layout_work() - before
    };
    let (one, two) = (work(1000), work(2000));
    eprintln!("layout of 1000 characters: {one} steps; 2000: {two}");
    assert!(two <= one * 5 / 2, "1000 characters: {one} steps; 2000: {two}");
    assert!(two <= 2000 * MAX_LAYOUT_STEPS_PER_CHAR, "2000 characters: {two} steps");
}

/// The most layout steps ([`crate::layout::layout_work`]) a character of plain area type may take.
/// The layouts these tests make take 2 to 15.
pub(crate) const MAX_LAYOUT_STEPS_PER_CHAR: usize = 32;

#[test]
fn tab_stops_position_text() {
    use vectorcraft_doc::{TabAlign, TabStop};
    let stop = |position: f64, align: TabAlign| TabStop { position, align, leader: String::new(), align_on: '.' };
    let x_of = |t: &TextObject, byte: usize| layout(db(), t).glyphs.iter().find(|g| g.byte == byte).map(|g| g.origin.x).unwrap();
    // Default stops every 36 pt.
    let mut t = point("a\tb", style(12.0));
    assert!((x_of(&t, 2) - 36.0).abs() < 1e-6);
    // A left stop at 100.
    t.para.tabs = vec![stop(100.0, TabAlign::Left)];
    assert!((x_of(&t, 2) - 100.0).abs() < 1e-6);
    // A right stop: the text after the tab ends at 200.
    let mut r = point("a\t12345", style(12.0));
    r.para.tabs = vec![stop(200.0, TabAlign::Right)];
    let lay = layout(db(), &r);
    let last = lay.glyphs.last().unwrap();
    assert!((last.origin.x + last.advance - 200.0).abs() < 1e-6);
    // A decimal stop: the decimal points of two lines line up.
    let mut d = point("x\t12.5\ny\t1234.75", style(12.0));
    d.para.tabs = vec![stop(150.0, TabAlign::Decimal)];
    let lay = layout(db(), &d);
    let dots: Vec<f64> = lay.glyphs.iter().filter(|g| d.plain_text()[g.byte..].starts_with('.')).map(|g| g.origin.x).collect();
    assert_eq!(dots.len(), 2);
    assert!((dots[0] - 150.0).abs() < 1e-6 && (dots[1] - 150.0).abs() < 1e-6, "{dots:?}");
    // Past the last explicit stop, default stops resume.
    let mut p = point("a\tb\tc", style(12.0));
    p.para.tabs = vec![stop(50.0, TabAlign::Left)];
    assert!((x_of(&p, 4) - 72.0).abs() < 1e-6);
}

#[test]
fn a_leading_tab_takes_its_width_in_the_line_and_the_justification() {
    // A tab at the start of area type is 36 pt wide: the line breaks and justifies around that,
    // so no line reaches past the frame's right edge (#2457).
    for justify in [Justify::Left, Justify::JustifyLeft] {
        let t =
            area("\tSample copy flows here while the layout takes shape. Swap these words", style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), justify);
        let lay = layout(db(), &t);
        let right = lay.glyphs.iter().filter(|g| !t.plain_text()[g.byte..].starts_with(' ')).map(|g| g.origin.x + g.advance).fold(0.0, f64::max);
        assert!(right <= 200.0 + 1e-6, "{justify:?}: the type reaches {right}");
        let first = lay.glyphs.iter().find(|g| g.byte == 1).map(|g| g.origin.x).unwrap();
        assert!((first - 36.0).abs() < 1e-6, "{justify:?}: the text after the tab starts at {first}");
    }
}

/// Right-aligned area type with tabs: the text before the last tab sits at its stops, measured from
/// the frame's left edge, and the text after the last tab against the right edge, as Illustrator's
/// own layout in a user's `.ai` (used locally, not committed) sets a list of an item and two
/// prices: with a right stop at 269.29 and a left one at 272.13, the item starts at 0, the first
/// price ends at 269.29 and the second ends on the edge.
#[test]
fn right_aligned_area_type_sets_the_text_after_its_last_tab_against_the_edge() {
    use vectorcraft_doc::{TabAlign, TabStop};
    let stop = |position: f64, align: TabAlign| TabStop { position, align, leader: String::new(), align_on: '.' };
    let frame = Rect::new(0.0, 0.0, 336.0, 100.0);
    let mut t = area("Item\t12.50\t24.00", style(13.0), frame, Justify::Right);
    t.para.tabs = vec![stop(269.29, TabAlign::Right), stop(272.13, TabAlign::Left)];
    let lay = layout(db(), &t);
    let glyph = |byte: usize| lay.glyphs.iter().find(|g| g.byte == byte).unwrap();
    let end = |byte: usize| glyph(byte).origin.x + glyph(byte).advance;
    assert!(glyph(0).origin.x.abs() < 1e-6, "the item starts at the left edge: {}", glyph(0).origin.x);
    let first_price_end = "Item\t12.50".len() - 1;
    assert!((end(first_price_end) - 269.29).abs() < 1e-6, "the first price ends on its right stop: {}", end(first_price_end));
    let last = t.plain_text().len() - 1;
    assert!((end(last) - 336.0).abs() < 1e-6, "the last price ends on the edge: {}", end(last));
    // One tab: the text after it is against the edge, whatever its stop.
    let mut one = area("Another item\t8.00", style(13.0), frame, Justify::Right);
    one.para.tabs = t.para.tabs.clone();
    let lay = layout(db(), &one);
    let first = lay.glyphs.first().unwrap();
    let last = lay.glyphs.last().unwrap();
    assert!(
        first.origin.x.abs() < 1e-6 && (last.origin.x + last.advance - 336.0).abs() < 1e-6,
        "{} {}",
        first.origin.x,
        last.origin.x + last.advance
    );
    // A tab ending the line (a heading in the user's file): the text before it at the left edge,
    // the tab to the right edge.
    let lay = layout(db(), &area("Heading\t\nNext", style(13.0), frame, Justify::Right));
    assert!(lay.glyphs.first().unwrap().origin.x.abs() < 1e-6, "{}", lay.glyphs.first().unwrap().origin.x);
    let tab = lay.glyphs.iter().find(|g| g.byte == 7).unwrap();
    assert!((tab.origin.x + tab.advance - 336.0).abs() < 1e-6, "the tab ends at {}", tab.origin.x + tab.advance);
    // Text after the last tab that breaks with a hyphen: the hyphen ends on the edge too.
    let text = "A\tinternationalization";
    let mut hyphenated = area(text, style(13.0), Rect::new(0.0, 0.0, 100.0, 200.0), Justify::Right);
    hyphenated.para.hyphenate = true;
    hyphenated.para.composer = vectorcraft_doc::Composer::SingleLine;
    let lay = layout(db(), &hyphenated);
    let line = &lay.lines[0];
    assert!(line.end > 2 && line.end < text.len(), "the first line breaks inside the word: {line:?}");
    let last = lay.glyphs.get(line.glyph_end - 1).unwrap();
    assert!((last.origin.x + last.advance - 100.0).abs() < 1e-6, "the hyphen ends at {}", last.origin.x + last.advance);
    // Without a tab, the line is right aligned as a whole.
    let lay = layout(db(), &area("Name", style(13.0), frame, Justify::Right));
    assert!(lay.glyphs.first().unwrap().origin.x > 200.0);
}

#[test]
fn a_centred_or_right_aligned_line_sets_its_tabs_as_if_it_started_at_the_left() {
    use vectorcraft_doc::{TabAlign, TabStop};
    // "A<tab>B" with a stop at 100 pt is 100 pt plus B wide whatever the alignment: the whole line
    // moves, the gap between A and B stays 100 pt, and a right aligned line ends on the edge (#2457).
    // (Right aligned area type sets the text after its last tab against the edge instead: see
    // `right_aligned_area_type_sets_the_text_after_its_last_tab_against_the_edge`.)
    for justify in [Justify::Center, Justify::JustifyCenter, Justify::JustifyRight] {
        let mut t = area("A\tB", style(12.0), Rect::new(0.0, 0.0, 200.0, 100.0), justify);
        t.para.tabs = vec![TabStop { position: 100.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
        let lay = layout(db(), &t);
        let at = |byte: usize| lay.glyphs.iter().find(|g| g.byte == byte).map(|g| g.origin.x).unwrap();
        assert!((at(2) - at(0) - 100.0).abs() < 1e-6, "{justify:?}: A at {}, B at {}", at(0), at(2));
        if matches!(justify, Justify::Right | Justify::JustifyRight) {
            let b = lay.glyphs.iter().find(|g| g.byte == 2).unwrap();
            assert!((b.origin.x + b.advance - 200.0).abs() < 1e-6, "{justify:?}: the line ends at {}", b.origin.x + b.advance);
        }
    }
}

#[test]
fn tab_leaders_line_up_from_line_to_line_and_stop_short_of_the_stop() {
    use vectorcraft_doc::{TabAlign, TabStop};
    let mut t = point("A\t1\nAAAAA\t2", style(12.0));
    t.para.tabs = vec![TabStop { position: 120.0, align: TabAlign::Left, leader: ".".into(), align_on: '.' }];
    let lay = layout(db(), &t);
    // The left edges of the dots of each line's tab.
    let dots = |byte: usize| -> Vec<f64> {
        let tab = lay.glyphs.iter().find(|g| g.byte == byte).unwrap();
        let mut xs: Vec<f64> = vec![];
        for el in tab.outline.elements() {
            if let kurbo::PathEl::MoveTo(p) = el {
                xs.push(p.x);
            }
        }
        xs.sort_by(f64::total_cmp);
        xs.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        xs
    };
    let (short, long) = (dots(1), dots(9));
    assert!(short.len() > long.len() && long.len() > 10, "{short:?} {long:?}");
    // The longer line's dots are the shorter line's last ones, at the same x.
    let tail = &short[short.len() - long.len()..];
    // test-lint: allow all-unguarded tail is as long as long, which has more than 10 dots
    assert!(tail.iter().zip(&long).all(|(a, b)| (a - b).abs() < 1e-6), "{tail:?} {long:?}");
    assert!(short.last().is_some_and(|&x| x < 120.0));
}

/// Bullets: a list paragraph's first line starts with its bullet, glyphs that stand for no
/// character, in the run and size of the paragraph's first character. After the bullet the text
/// starts at the left indent, and the lines it wraps to start there too. The caret before the
/// first character stands at the text, a click on the bullet puts it there, an underline leaves
/// the bullet out, and a paragraph without text has no bullet.
#[test]
fn a_list_paragraph_starts_with_its_bullet_and_its_text_at_the_left_indent() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let bulleted = |text: &str, size: f64| {
        let mut t = area(text, style(size), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left);
        t.para.left_indent = 18.0;
        t.para.first_line_indent = -18.0;
        t.para.list = Some(ParaList::bulleted(Bullet::Dot));
        t
    };
    let t = bulleted(LOREM, 12.0);
    let lay = layout(db(), &t);
    assert_eq!(lay.markers.len(), 1, "{:?}", lay.markers);
    let m = &lay.markers[0];
    assert_eq!((m.text.as_str(), m.glyphs.start, m.glyphs.len()), ("\u{2022}", lay.lines[0].glyph_start, 2));
    let marker = &lay.glyphs[m.glyphs.clone()];
    assert!(marker.iter().all(|g| g.len == 0 && g.byte == 0 && g.run == 0 && g.line == 0), "{marker:?}");
    assert!(marker[0].origin.x.abs() < 1e-6, "the bullet starts the first line at its first-line indent: {}", marker[0].origin.x);
    assert!(!marker[0].outline.elements().is_empty() && marker[1].outline.elements().is_empty(), "the bullet draws, its tab doesn't");
    assert!((marker[1].origin.x + marker[1].advance - 18.0).abs() < 1e-6, "the tab reaches the left indent");
    // The text starts at the left indent on the first line and on every line it wraps to.
    assert!(lay.lines.len() > 2, "the paragraph wraps");
    for (i, line) in lay.lines.iter().enumerate() {
        let first = lay.glyphs[line.glyph_start..line.glyph_end].iter().find(|g| g.len > 0).unwrap();
        assert!((first.origin.x - 18.0).abs() < 1e-6, "line {i} starts at {}", first.origin.x);
    }
    let (top, _) = caret_position(&lay, 0);
    assert!((top.x - 18.0).abs() < 1e-6, "the caret before the first character: {top:?}");
    assert_eq!(hit_byte(&lay, Point::new(marker[0].origin.x + 1.0, lay.lines[0].baseline - 3.0)), 0);
    // A selection from the paragraph's start highlights the text, not the bullet.
    let quads = selection_quads(&lay, 0, 5);
    assert!((quads[0][0].x - 18.0).abs() < 1e-6, "the selection starts at the text: {:?}", quads[0]);
    // The bullet takes the size of the paragraph's first character.
    let big = layout(db(), &bulleted(LOREM, 24.0));
    assert!((big.glyphs[0].advance - 2.0 * lay.glyphs[0].advance).abs() < 1e-6, "{} {}", big.glyphs[0].advance, lay.glyphs[0].advance);
    // A baseline shift or rotation of the first character leaves the bullet on the baseline.
    let mut raised = bulleted("Raised", 12.0);
    raised.runs[0].style.baseline_shift = 5.0;
    raised.runs[0].style.rotation = 30.0;
    let lay = layout(db(), &raised);
    let (bullet, first) = (&lay.glyphs[0], lay.glyphs.iter().find(|g| g.len > 0).unwrap());
    assert!((bullet.xf.translation().y - lay.lines[0].baseline).abs() < 1e-6, "{:?}", bullet.xf);
    assert!((bullet.xf.as_coeffs()[1]).abs() < 1e-9 && first.xf.as_coeffs()[1].abs() > 1e-3, "the bullet isn't rotated");
    // An underline starts at the text, not under the bullet.
    let mut underlined = bulleted("Underlined", 12.0);
    underlined.runs[0].style.underline = true;
    let lay = layout(db(), &underlined);
    let bars = decorations(&lay, db(), &underlined);
    assert_eq!(bars.len(), 1);
    assert!((bars[0].1.bounding_box().x0 - 18.0).abs() < 1e-6, "{:?}", bars[0].1.bounding_box());
    // Only the paragraphs with text have a bullet.
    let lay = layout(db(), &bulleted("One\n\nThree", 12.0));
    assert_eq!(lay.markers.iter().map(|m| lay.glyphs[m.glyphs.start].byte).collect::<Vec<_>>(), [0, 5]);
}

/// Bullets: in vertical type the bullet is drawn the same whether or not the paragraph's first
/// characters are set tate-chu-yoko.
#[test]
fn a_vertical_list_paragraphs_bullet_is_not_set_tate_chu_yoko() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let bullet = |tcy: bool| {
        let mut t = point("", style(12.0));
        t.vertical = true;
        t.runs = vec![TextRun::new("12", CharStyle { tate_chu_yoko: tcy, ..style(12.0) }), TextRun::new(" vertical", style(12.0))];
        t.para.list = Some(ParaList::bulleted(Bullet::Dot));
        let lay = layout(db(), &t);
        let g = &lay.glyphs[lay.markers[0].glyphs.start];
        (g.advance, g.xf)
    };
    let (plain, set) = (bullet(false), bullet(true));
    let same = (plain.0 - set.0).abs() < 1e-9 && plain.1.as_coeffs().iter().zip(set.1.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-9);
    assert!(same, "{plain:?} {set:?}");
}

/// Bullets: a right-to-left list paragraph starts at its right with the bullet, then the gap, then
/// the text, and the caret before its first character stands at the text.
#[test]
fn a_right_to_left_list_paragraph_starts_with_its_bullet_at_the_right() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let mut t = area("שלום עולם", style(12.0), Rect::new(0.0, 0.0, 200.0, 100.0), Justify::Auto);
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let lay = layout(db(), &t);
    let m = &lay.markers[0];
    assert_eq!(m.tab, m.glyphs.start, "the tab is drawn first, left of the bullet");
    assert_eq!((lay.marker_text(m.tab), lay.marker_text(m.glyphs.start + 1)), (Some("\t"), Some("\u{2022}")));
    let (tab, bullet) = (&lay.glyphs[m.tab], &lay.glyphs[m.glyphs.start + 1]);
    assert!((bullet.origin.x + bullet.advance - 200.0).abs() < 1e-6, "the bullet ends the line at the right: {bullet:?}");
    assert!((tab.origin.x + tab.advance - bullet.origin.x).abs() < 1e-6, "the gap is right before the bullet");
    let text_right = lay.glyphs.iter().filter(|g| g.len > 0).map(|g| g.origin.x + g.advance).fold(0.0, f64::max);
    assert!((text_right - tab.origin.x).abs() < 1e-6, "the text ends at the gap: {text_right} {}", tab.origin.x);
    let (top, _) = caret_position(&lay, 0);
    assert!((top.x - text_right).abs() < 1e-6, "the caret before the first character: {top:?}");
    // A selection across two right-to-left list items highlights their characters alone.
    let mut two = area("שלום\nעולם", style(12.0), Rect::new(0.0, 0.0, 200.0, 100.0), Justify::Auto);
    two.para.list = Some(ParaList::bulleted(Bullet::Dot));
    let lay = layout(db(), &two);
    assert_eq!(lay.markers.len(), 2);
    let quads = selection_quads(&lay, 0, two.plain_text().len());
    assert_eq!(quads.len(), lay.glyphs.iter().filter(|g| g.len > 0).count(), "one quad per character glyph: {quads:?}");
}

/// Bullets: a right-to-left list paragraph has its indents mirrored. Its bullet hangs at the right,
/// its right indent is kept at the left, and the lines it wraps to start at the right where the
/// first line's text starts after the bullet. A right-to-left paragraph without a list keeps its
/// left and first-line indents at the left, and a left-to-right list keeps its bullet at the left.
#[test]
fn a_right_to_left_list_paragraph_mirrors_its_hanging_indent() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let hebrew = "שלום עולם ".repeat(12);
    let para = |text: &str, justify: Justify, list: bool| {
        let mut t = area(text.trim_end(), style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), justify);
        t.para.left_indent = 18.0;
        t.para.first_line_indent = -18.0;
        t.para.right_indent = 5.0;
        t.para.list = list.then(|| ParaList::bulleted(Bullet::Dot));
        t
    };
    // The left and right ends of line `k`'s glyphs, its spaces left out.
    let ends = |t: &TextObject, lay: &TextLayout, k: usize| {
        let line = &lay.lines[k];
        let text = t.plain_text();
        let glyphs = lay.glyphs[line.glyph_start..line.glyph_end].iter().filter(|g| !text[g.byte..].starts_with(' '));
        let (l, r) = glyphs.fold((f64::MAX, f64::MIN), |(l, r), g| (l.min(g.origin.x), r.max(g.origin.x + g.advance)));
        (l, r)
    };
    let close = |(l, r): (f64, f64), (el, er): (f64, f64)| (l - el).abs() < 1e-6 && (r - er).abs() < 1e-6;
    for justify in [Justify::Auto, Justify::JustifyLeft] {
        let t = para(&hebrew, justify, true);
        let lay = layout(db(), &t);
        assert!(lay.lines.len() > 2, "{justify:?}: the paragraph wraps");
        let m = &lay.markers[0];
        let (tab, bullet) = (&lay.glyphs[m.tab], &lay.glyphs[m.glyphs.start + 1]);
        assert!((bullet.origin.x + bullet.advance - 200.0).abs() < 1e-6, "{justify:?}: the bullet ends the first line at the right: {bullet:?}");
        assert!(
            (tab.origin.x - 182.0).abs() < 1e-6,
            "{justify:?}: the text after the bullet starts at the left indent from the right: {}",
            tab.origin.x
        );
        // Justify with Last Line Aligned Left sets the last line at the left.
        let wrapped = if justify == Justify::JustifyLeft { 1..lay.lines.len() - 1 } else { 1..lay.lines.len() };
        for k in wrapped {
            let (_, r) = ends(&t, &lay, k);
            assert!((r - tab.origin.x).abs() < 1e-6, "{justify:?}: line {k}'s right edge is at {r}, the first line's text's at {}", tab.origin.x);
        }
        if justify == Justify::JustifyLeft {
            assert!(close(ends(&t, &lay, 0), (5.0, 200.0)), "the first line: {:?}", ends(&t, &lay, 0));
            assert!(close(ends(&t, &lay, 1), (5.0, 182.0)), "a wrapped line: {:?}", ends(&t, &lay, 1));
        }
    }
    // Without a list a right-to-left paragraph keeps its indents: the left and first-line indents
    // at the left, the right indent at the right.
    let t = para(&hebrew, Justify::JustifyLeft, false);
    let lay = layout(db(), &t);
    assert!(lay.markers.is_empty() && lay.lines.len() > 2);
    assert!(close(ends(&t, &lay, 0), (0.0, 195.0)), "the first line: {:?}", ends(&t, &lay, 0));
    assert!(close(ends(&t, &lay, 1), (18.0, 195.0)), "a wrapped line: {:?}", ends(&t, &lay, 1));
    // A left-to-right list, and a right-to-left one whose lines a Standard composer sets in typed
    // order: the bullet at the left, every line's text at the left indent.
    for (text, composer) in [(LOREM, Composer::EveryLine), (hebrew.as_str(), Composer::StandardEveryLine)] {
        let mut t = para(text, Justify::JustifyLeft, true);
        t.para.composer = composer;
        let lay = layout(db(), &t);
        assert!(lay.lines.len() > 2, "{composer:?}");
        assert!(lay.glyphs[lay.markers[0].glyphs.start].origin.x.abs() < 1e-6, "{composer:?}: the bullet starts the first line");
        assert!(close(ends(&t, &lay, 0), (0.0, 195.0)), "{composer:?}, the first line: {:?}", ends(&t, &lay, 0));
        assert!(close(ends(&t, &lay, 1), (18.0, 195.0)), "{composer:?}, a wrapped line: {:?}", ends(&t, &lay, 1));
    }
}

/// Bullets: area type in a frame that isn't a rectangle, centered vertically, flows again until it
/// settles, and keeps one marker for each list paragraph, at that paragraph's bullet.
#[test]
fn vertically_centered_list_paragraphs_in_a_round_frame_keep_one_bullet_each() {
    use vectorcraft_doc::VerticalAlign;
    use vectorcraft_doc::text::{Bullet, ParaList};
    let text = format!("{LOREM}\n{LOREM}");
    let frame = kurbo::Ellipse::new((150.0, 150.0), (150.0, 150.0), 0.0).to_path(0.1);
    let mut t = area(&text, style(12.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&frame) };
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let top = layout(db(), &t);
    t.area.vertical_align = VerticalAlign::Center;
    let lay = layout(db(), &t);
    assert!(lay.lines[0].baseline > top.lines[0].baseline + 1.0, "the text moves down");
    let starts: Vec<usize> = lay.markers.iter().map(|m| m.glyphs.start).collect();
    assert_eq!(starts.len(), 2, "{:?}", lay.markers);
    for (m, para_start) in lay.markers.iter().zip([0, LOREM.len() + 1]) {
        let glyphs = &lay.glyphs[m.glyphs.clone()];
        assert!(glyphs.iter().all(|g| g.len == 0 && g.byte == para_start), "{m:?}: {glyphs:?}");
        assert!(!glyphs[0].outline.elements().is_empty(), "the bullet draws");
    }
}

/// Bullets: in a frame narrower at the top than the bullet, its gap and the first word, the first
/// line goes down to where they fit, and every line stays inside the frame.
#[test]
fn a_list_paragraph_starts_where_its_bullet_and_first_word_fit() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let mut triangle = BezPath::new();
    triangle.move_to((150.0, 0.0));
    triangle.line_to((300.0, 300.0));
    triangle.line_to((0.0, 300.0));
    triangle.close_path();
    let mut t = area("Extraordinarily long words follow", style(12.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&triangle) };
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let lay = layout(db(), &t);
    assert_eq!(lay.markers.len(), 1);
    for (i, line) in lay.lines.iter().enumerate() {
        for g in &lay.glyphs[line.glyph_start..line.glyph_end] {
            let (l, r) = (g.origin.x, g.origin.x + g.advance);
            assert!(l >= line.avail.0 - 0.01 && r <= line.avail.1 + 0.01, "line {i}: {l}..{r} outside {:?}", line.avail);
        }
    }
}

/// Bullets: type on a path starts with its bullet and the gap after it, the caret before its
/// first character stands at the text, and a selection of the text highlights the characters
/// alone.
#[test]
fn type_on_a_path_starts_with_its_bullet() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((500.0, 50.0));
    let mut t = point("Path", style(20.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    t.para.list = Some(ParaList::bulleted(Bullet::Dot));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let lay = layout(db(), &t);
    assert_eq!(lay.markers.len(), 1, "{:?}", lay.markers);
    let m = &lay.markers[0];
    assert_eq!((m.glyphs.clone(), m.tab, lay.marker_text(0)), (0..2, 1, Some("\u{2022}")));
    assert!(lay.glyphs[0].origin.x.abs() < 1e-6 && !lay.glyphs[0].outline.elements().is_empty(), "{:?}", lay.glyphs[0].origin);
    let first = lay.glyphs.iter().find(|g| g.len > 0).unwrap();
    assert!((first.origin.x - 18.0).abs() < 1e-6, "the text starts at {}", first.origin.x);
    let (top, _) = caret_position(&lay, 0);
    assert!((top.x - 18.0).abs() < 1e-6, "the caret before the first character: {top:?}");
    let quads = selection_quads(&lay, 0, 4);
    assert_eq!(quads.len(), 4, "one quad per character");
    assert!(quads.iter().all(|q| q[0].x >= 18.0 - 1e-6), "{quads:?}");
    // A right-to-left list item on a path reads from its bullet: the bullet is drawn right of the
    // text, with the gap between them.
    let mut rtl = point("שלום", style(20.0));
    rtl.kind = t.kind.clone();
    rtl.para = t.para.clone();
    let lay = layout(db(), &rtl);
    let m = &lay.markers[0];
    let (tab, bullet) = (&lay.glyphs[m.tab], &lay.glyphs[m.glyphs.start + 1]);
    let text_right = lay.glyphs.iter().filter(|g| g.len > 0).map(|g| g.origin.x + g.advance).fold(f64::MIN, f64::max);
    assert!((tab.origin.x - text_right).abs() < 1e-6 && (bullet.origin.x - tab.origin.x - tab.advance).abs() < 1e-6, "{tab:?} {bullet:?}");
    assert!((tab.advance + bullet.advance - 18.0).abs() < 1e-6, "the bullet and its gap take the left indent: {} {}", tab.advance, bullet.advance);
    // Optical Margin Alignment leaves a dash bullet at the start bracket, with room before it.
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.1, end: None };
    t.para.list = Some(ParaList::bulleted(Bullet::Dash));
    for optical in [false, true] {
        t.optical_margin = optical;
        let lay = layout(db(), &t);
        assert!((lay.glyphs[0].origin.x - 50.0).abs() < 1e-6, "optical {optical}: the dash starts at {}", lay.glyphs[0].origin.x);
    }
}

/// Bullets: after the bullet the text starts at an explicit tab stop that comes before the left
/// indent, at the next stop past the bullet when the bullet reaches past the left indent, and a
/// line holds the bullet and the start of its first word however narrow the frame. Justified lines
/// and Optical Margin Alignment leave the bullet and the gap after it as they are.
#[test]
fn a_list_paragraph_starts_its_text_at_the_next_tab_stop_after_the_bullet() {
    use vectorcraft_doc::text::{Bullet, ParaList};
    use vectorcraft_doc::{TabAlign, TabStop};
    let text_x = |t: &TextObject| layout(db(), t).glyphs.iter().find(|g| g.byte == 0 && g.len > 0).map(|g| g.origin.x).unwrap();
    for (text, justify, optical) in
        [(LOREM, Justify::JustifyLeft, false), (LOREM, Justify::Left, true), (LOREM, Justify::JustifyAll, true), ("Item", Justify::JustifyAll, false)]
    {
        let mut t = area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), justify);
        t.para.list = Some(ParaList::bulleted(Bullet::Dash));
        t.para.left_indent = 18.0;
        t.para.first_line_indent = -18.0;
        t.optical_margin = optical;
        let lay = layout(db(), &t);
        let marker = &lay.glyphs[lay.markers[0].glyphs.clone()];
        assert!(marker[0].origin.x.abs() < 1e-6, "{justify:?}, optical {optical}: the dash starts at {}", marker[0].origin.x);
        assert!((text_x(&t) - 18.0).abs() < 1e-6, "{justify:?}, optical {optical}: the text starts at {}", text_x(&t));
        if justify != Justify::Left && !optical {
            let line = &lay.lines[0];
            let ends = lay.glyphs[line.glyph_start..line.glyph_end]
                .iter()
                .filter(|g| !t.plain_text()[g.byte..].starts_with(' '))
                .map(|g| g.origin.x + g.advance)
                .fold(0.0, f64::max);
            assert!((ends - 200.0).abs() < 1e-6, "{justify:?}: the justified first line ends at {ends}");
        }
    }
    // A right-aligned item ends at the frame's right edge, its bullet and gap before it.
    let mut right = area("Item", style(12.0), Rect::new(0.0, 0.0, 200.0, 100.0), Justify::Right);
    right.para.list = Some(ParaList::bulleted(Bullet::Dot));
    right.para.left_indent = 18.0;
    right.para.first_line_indent = -18.0;
    let lay = layout(db(), &right);
    let last = lay.glyphs.last().unwrap();
    assert!((last.origin.x + last.advance - 200.0).abs() < 1e-6, "the line ends at {}", last.origin.x + last.advance);
    let marker = &lay.glyphs[lay.markers[0].glyphs.clone()];
    assert!((marker[1].origin.x + marker[1].advance - text_x(&right)).abs() < 1e-6, "the text follows the gap");
    let mut t = area("Item", style(12.0), Rect::new(0.0, 0.0, 200.0, 100.0), Justify::Left);
    t.para.list = Some(ParaList::bulleted(Bullet::Dash));
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    t.para.tabs = vec![TabStop { position: 12.0, align: TabAlign::Left, leader: String::new(), align_on: '.' }];
    assert!((text_x(&t) - 12.0).abs() < 1e-6, "{}", text_x(&t));
    // No indents: the bullet starts the line and the text goes to the next default stop.
    t.para.tabs.clear();
    t.para.left_indent = 0.0;
    t.para.first_line_indent = 0.0;
    assert!((text_x(&t) - 36.0).abs() < 1e-6, "{}", text_x(&t));
    // A frame with no room for a letter after the bullet: the first line still holds the bullet and
    // the word's first letter.
    let mut narrow = area("Pneumonoultramicroscopic", style(12.0), Rect::new(0.0, 0.0, 20.0, 400.0), Justify::Left);
    narrow.para.list = Some(ParaList::bulleted(Bullet::Dot));
    narrow.para.left_indent = 18.0;
    narrow.para.first_line_indent = -18.0;
    let lay = layout(db(), &narrow);
    let first = &lay.glyphs[lay.lines[0].glyph_start..lay.lines[0].glyph_end];
    assert!(first.iter().any(|g| g.len > 0), "the first line holds more than the bullet: {:?}", lay.lines);
}

/// The list markers of `t`'s layout, in text order.
fn marker_texts(t: &TextObject) -> Vec<String> {
    layout(db(), t).markers.iter().map(|m| m.text.clone()).collect()
}

/// Area type `text` whose paragraphs have the lists `lists` and an 18 pt hanging indent.
fn listed(text: &str, lists: &[Option<vectorcraft_doc::text::ParaList>]) -> TextObject {
    let mut t = area(text, style(12.0), Rect::new(0.0, 0.0, 200.0, 400.0), Justify::Left);
    t.para.left_indent = 18.0;
    t.para.first_line_indent = -18.0;
    let styles = lists.iter().map(|&list| vectorcraft_doc::ParaStyle { list, ..t.para.clone() }).collect();
    t.set_paragraph_styles(styles);
    t
}

/// Numbered lists: each list paragraph starts with its number and a period, counted through the
/// list paragraphs before it, and its text starts at the left indent after the number. An empty
/// paragraph has no number and is not counted, a bulleted paragraph keeps its bullet and is not
/// counted, and a paragraph in no list starts the count again. Each number style writes its
/// numbers and rolls over, and a number wider than the indent takes the text to the next tab stop.
#[test]
fn numbered_list_paragraphs_are_numbered_in_order() {
    use vectorcraft_doc::text::{Bullet, NumberStyle, ParaList};
    let numbered = Some(ParaList::numbered(NumberStyle::Arabic));
    let t = listed("One\nTwo\nThree", &[numbered; 3]);
    assert_eq!(marker_texts(&t), ["1.", "2.", "3."]);
    let lay = layout(db(), &t);
    for (k, m) in lay.markers.iter().enumerate() {
        let number = &lay.glyphs[m.glyphs.start];
        let line = &lay.lines[number.line];
        let text = lay.glyphs[line.glyph_start..line.glyph_end].iter().find(|g| g.len > 0).unwrap();
        assert!(number.origin.x.abs() < 1e-6 && (text.origin.x - 18.0).abs() < 1e-6, "item {k}: {} {}", number.origin.x, text.origin.x);
        assert_eq!((m.tab, lay.marker_text(m.tab)), (m.glyphs.end - 1, Some("\t")), "item {k}");
    }
    assert_eq!(marker_texts(&listed("One\n\nTwo", &[numbered; 3])), ["1.", "2."]);
    assert_eq!(marker_texts(&listed("A\nB\nC\nD\nE", &[numbered, numbered, None, numbered, numbered])), ["1.", "2.", "1.", "2."]);
    assert_eq!(marker_texts(&listed("A\nB\nC", &[numbered, Some(ParaList::bulleted(Bullet::Dash)), numbered])), ["1.", "\u{2013}", "2."]);
    // The count goes on from the earlier frames of a thread.
    let mut t = listed("One\nTwo", &[numbered; 2]);
    t.list_count = 9;
    assert_eq!(marker_texts(&t), ["10.", "11."]);
    // Each style, from the count before its rollover.
    for (style, before, numbers) in [
        (NumberStyle::Arabic, 0, ["1.", "2."]),
        (NumberStyle::UpperLetters, 25, ["Z.", "AA."]),
        (NumberStyle::LowerLetters, 25, ["z.", "aa."]),
        (NumberStyle::UpperRoman, 3, ["IV.", "V."]),
        (NumberStyle::LowerRoman, 8, ["ix.", "x."]),
        (NumberStyle::TwoDigits, 98, ["99.", "100."]),
        (NumberStyle::ThreeDigits, 998, ["999.", "1000."]),
    ] {
        let mut t = listed("One\nTwo", &[Some(ParaList::numbered(style)); 2]);
        t.list_count = before;
        assert_eq!(marker_texts(&t), numbers, "{style:?}");
    }
    // "1000." is wider than the 18 pt before the left indent: the text goes to the next default stop.
    let mut wide = listed("One", &[Some(ParaList::numbered(NumberStyle::ThreeDigits))]);
    wide.list_count = 999;
    let lay = layout(db(), &wide);
    let number_width: f64 = lay.glyphs[..lay.markers[0].tab].iter().map(|g| g.advance).sum();
    let text = lay.glyphs.iter().find(|g| g.len > 0).unwrap();
    assert!(number_width > 18.0 && (text.origin.x - 36.0).abs() < 1e-6, "{number_width} {}", text.origin.x);
    // Type on a path numbers its paragraphs too.
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((500.0, 50.0));
    let mut on_path = listed("One\nTwo", &[numbered; 2]);
    on_path.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    assert_eq!(marker_texts(&on_path), ["1.", "2."]);
}

/// Numbered lists: a right-to-left list paragraph's number ends its first line at the right and
/// reads left to right, with its period at its left and the gap before the text left of that. In
/// vertical type its digits keep their order, and its period is below them.
#[test]
fn a_right_to_left_numbered_paragraph_has_its_period_left_of_its_number() {
    use vectorcraft_doc::text::{NumberStyle, ParaList};
    let numbered = Some(ParaList::numbered(NumberStyle::Arabic));
    // The glyphs of "1", "2" and "." in a left-to-right "12.".
    let mut ltr = listed("One", &[numbered]);
    ltr.list_count = 11;
    let lay = layout(db(), &ltr);
    let gids: Vec<u32> = lay.glyphs[..lay.markers[0].tab].iter().map(|g| g.gid).collect();
    assert_eq!(gids.len(), 3, "{gids:?}");
    let mut rtl = listed("שלום עולם", &[numbered]);
    rtl.edit_paras(None, |p| p.justify = Justify::Auto);
    rtl.list_count = 11;
    let lay = layout(db(), &rtl);
    let m = &lay.markers[0];
    assert_eq!(m.text, "12.");
    assert_eq!(m.tab, m.glyphs.start, "the gap is drawn first, left of the number");
    let drawn = &lay.glyphs[m.glyphs.start + 1..m.glyphs.end];
    assert_eq!(drawn.iter().map(|g| g.gid).collect::<Vec<_>>(), [gids[2], gids[0], gids[1]], "drawn left to right: the period, 1, 2");
    assert!(drawn.windows(2).all(|w| w[0].origin.x < w[1].origin.x), "{drawn:?}");
    let last = drawn.last().unwrap();
    assert!((last.origin.x + last.advance - 200.0).abs() < 1e-6, "the number ends the line at the right: {last:?}");
    // In vertical type two digits stand side by side across the column, and four follow one another
    // down it. The period is below them.
    rtl.vertical = true;
    for (before, text, across) in [(11, "12.", true), (2025, "2026.", false)] {
        (ltr.list_count, rtl.list_count) = (before, before);
        let typed = layout(db(), &ltr);
        let gids: Vec<u32> = typed.glyphs[..typed.markers[0].tab].iter().map(|g| g.gid).collect();
        let lay = layout(db(), &rtl);
        let m = &lay.markers[0];
        assert_eq!(m.text, text);
        let drawn = &lay.glyphs[m.glyphs.start..m.tab];
        assert_eq!(drawn.iter().map(|g| g.gid).collect::<Vec<_>>(), gids, "{text}: the digits in order, then the period");
        // Where each glyph is drawn: the digits across the column share their pen.
        let at: Vec<_> = drawn.iter().map(|g| g.xf.translation()).collect();
        let (period, digits) = at.split_last().unwrap();
        for w in digits.windows(2) {
            let (right, down) = (w[1].x - w[0].x, w[1].y - w[0].y);
            let (along, aside) = if across { (right, down) } else { (down, right) };
            assert!(along > 1.0 && aside.abs() < 1e-6, "{text}: {at:?}");
        }
        assert!(digits.iter().all(|digit| digit.y < period.y), "{text}: the period is below the digits: {at:?}");
    }
}

/// Bullets and Numbering › Alignment: Left puts a list paragraph's marker at the first line's
/// start, and Right puts it against the text, which starts at the same place with either. Numbers
/// of different widths aligned right end at the same place, the caret before the first character
/// stands at the text, and the lines the paragraph wraps to start at the left indent. A number
/// wider than the room before the left indent takes the text to the next tab stop and ends there.
/// In a right-to-left paragraph, a marker aligned right starts where the text ends.
#[test]
fn a_list_marker_aligned_right_ends_where_the_text_starts() {
    use vectorcraft_doc::text::{Bullet, ListAlign, NumberStyle, ParaList};
    // Each marker's characters' left and right edges, and where its line's text starts.
    let spans = |t: &TextObject| -> Vec<(f64, f64, f64)> {
        let lay = layout(db(), t);
        let mut out = vec![];
        for m in &lay.markers {
            let chars: Vec<usize> = m.glyphs.clone().filter(|&i| i != m.tab).collect();
            let left = chars.iter().map(|&i| lay.glyphs[i].origin.x).fold(f64::MAX, f64::min);
            let right = chars.iter().map(|&i| lay.glyphs[i].origin.x + lay.glyphs[i].advance).fold(f64::MIN, f64::max);
            let line = &lay.lines[lay.glyphs[m.tab].line];
            let text = lay.glyphs[line.glyph_start..line.glyph_end].iter().find(|g| g.len > 0).unwrap();
            out.push((left, right, text.origin.x));
        }
        out
    };
    let numbered = |align: ListAlign, count: u32| {
        let mut t = listed("One\nTwo", &[Some(ParaList::numbered(NumberStyle::Arabic).aligned(align)); 2]);
        t.list_count = count;
        t
    };
    // "9." and "10.": aligned left, both start at the first-line indent (0); aligned right, both end
    // at the left indent (18), where the text starts either way.
    let left = spans(&numbered(ListAlign::Left, 8));
    let right = spans(&numbered(ListAlign::Right, 8));
    assert_eq!((left.len(), right.len()), (2, 2));
    for (k, ((l0, r0, text0), (l, r, text))) in left.iter().zip(&right).enumerate() {
        assert!(l0.abs() < 1e-6 && (text0 - 18.0).abs() < 1e-6, "item {k} aligned left: {l0} {text0}");
        assert!((r - 18.0).abs() < 1e-6 && (text - text0).abs() < 1e-6, "item {k} aligned right ends at the text: {r} {text}");
        assert!(((r - l) - (r0 - l0)).abs() < 1e-6, "item {k} keeps its width");
    }
    assert!(right[1].0 < right[0].0, "the wider number starts further left: {right:?}");
    let t = numbered(ListAlign::Right, 0);
    let lay = layout(db(), &t);
    let m = &lay.markers[0];
    assert_eq!((m.tab, lay.marker_text(m.tab), lay.marker_text(m.glyphs.start + 1)), (m.glyphs.start, Some("\t"), Some("1.")));
    let (top, _) = caret_position(&lay, 0);
    assert!((top.x - 18.0).abs() < 1e-6, "the caret before the first character: {top:?}");
    // A wrapped paragraph's other lines start at the left indent.
    let long = listed(LOREM, &[Some(ParaList::bulleted(Bullet::Dot).aligned(ListAlign::Right))]);
    let lay = layout(db(), &long);
    assert!(lay.lines.len() > 2, "the paragraph wraps");
    for (i, line) in lay.lines.iter().enumerate() {
        let first = lay.glyphs[line.glyph_start..line.glyph_end].iter().find(|g| g.len > 0).unwrap();
        assert!((first.origin.x - 18.0).abs() < 1e-6, "line {i} starts at {}", first.origin.x);
    }
    let bullet = &spans(&long)[0];
    assert!((bullet.1 - 18.0).abs() < 1e-6 && bullet.0 > 0.0, "{bullet:?}");
    // "1000." is wider than the 18 pt before the left indent: the text and the number's end go to
    // the next default stop.
    let mut wide = listed("One", &[Some(ParaList::numbered(NumberStyle::ThreeDigits).aligned(ListAlign::Right))]);
    wide.list_count = 999;
    let (_, end, text) = spans(&wide)[0];
    assert!((text - 36.0).abs() < 1e-6 && (end - 36.0).abs() < 1e-6, "{end} {text}");
    // Right to left: aligned left the bullet ends the line at the right; aligned right it starts
    // where the text ends, and the text ends where it does aligned left.
    let rtl = |align: ListAlign| {
        let mut t = listed("שלום עולם", &[Some(ParaList::bulleted(Bullet::Dot).aligned(align))]);
        t.edit_paras(None, |p| p.justify = Justify::Auto);
        let lay = layout(db(), &t);
        let m = &lay.markers[0];
        let bullet = m.glyphs.clone().find(|&i| i != m.tab).map(|i| (lay.glyphs[i].origin.x, lay.glyphs[i].origin.x + lay.glyphs[i].advance));
        let text_right = lay.glyphs.iter().filter(|g| g.len > 0).map(|g| g.origin.x + g.advance).fold(0.0, f64::max);
        (bullet.unwrap(), text_right)
    };
    let ((_, end), text_left_aligned) = rtl(ListAlign::Left);
    assert!((end - 200.0).abs() < 1e-6, "{end}");
    let ((start, _), text_right_aligned) = rtl(ListAlign::Right);
    assert!((start - text_right_aligned).abs() < 1e-6 && (text_right_aligned - text_left_aligned).abs() < 1e-6, "{start} {text_right_aligned}");
}

/// A list paragraph breaks its lines where the same paragraph without a marker, its text at the
/// same indent, breaks them: with either marker alignment, a bullet or a letter, and either
/// composer, the marker and its gap count at their own width and the first word hyphenates.
#[test]
fn a_list_paragraph_breaks_its_lines_as_its_text_alone_does() {
    use vectorcraft_doc::text::{Bullet, ListAlign, NumberStyle, ParaList};
    let text = "Extraordinarily comprehensive typographical considerations notwithstanding everything.";
    // Each line's end, and whether it ends with a hyphen.
    let breaks = |list: Option<ParaList>, composer: vectorcraft_doc::Composer| {
        let mut t = area(text, style(14.0), Rect::new(0.0, 0.0, 98.0, 600.0), Justify::Left);
        t.para.left_indent = 18.0;
        t.para.first_line_indent = if list.is_some() { -18.0 } else { 0.0 };
        t.para.hyphenate = true;
        t.para.composer = composer;
        t.para.list = list;
        let lay = layout(db(), &t);
        let hyphen = |k: usize| lay.glyphs[k].len == 0 && lay.marker_of(k).is_none();
        lay.lines.iter().map(|l| (l.end, (l.glyph_start..l.glyph_end).any(hyphen))).collect::<Vec<_>>()
    };
    for composer in [vectorcraft_doc::Composer::SingleLine, vectorcraft_doc::Composer::EveryLine] {
        let alone = breaks(None, composer);
        assert!(alone.first().is_some_and(|&(_, hyphen)| hyphen), "the first word hyphenates: {alone:?}");
        for list in [ParaList::bulleted(Bullet::Dot), ParaList::numbered(NumberStyle::UpperLetters)] {
            for align in [ListAlign::Left, ListAlign::Right] {
                assert_eq!(breaks(Some(list.aligned(align)), composer), alone, "{composer:?} {list:?} {align:?}");
            }
        }
    }
}

/// List levels: a paragraph at a level past the first is set 18 pt further in for each level, its
/// marker, its text and the lines it wraps to; each level counts its own numbers, a deeper level
/// starting at 1 and a shallower one going on with its count, from the counts the earlier frames of
/// a thread carry. A right-to-left list paragraph is set that much further in from the right.
#[test]
fn a_list_paragraph_at_a_deeper_level_is_set_further_in_and_counts_on_its_own() {
    use vectorcraft_doc::text::{Bullet, ListCounts, NumberStyle, ParaList};
    let num = |level| Some(ParaList::numbered(NumberStyle::Arabic).at_level(level));
    let t = listed("One\nTwo\nThree\nFour\nFive\nSix\nSeven", &[num(1), num(2), num(2), num(3), num(2), num(1), num(2)]);
    assert_eq!(marker_texts(&t), ["1.", "1.", "2.", "1.", "3.", "2.", "1."]);
    let lay = layout(db(), &t);
    for (k, (m, level)) in lay.markers.iter().zip([1, 2, 2, 3, 2, 1, 2]).enumerate() {
        let number = &lay.glyphs[m.glyphs.start];
        let line = &lay.lines[number.line];
        let text = lay.glyphs[line.glyph_start..line.glyph_end].iter().find(|g| g.len > 0).unwrap();
        let step = 18.0 * f64::from(level - 1);
        assert!((number.origin.x - step).abs() < 1e-6, "item {k}: the number starts at {}", number.origin.x);
        assert!((text.origin.x - 18.0 - step).abs() < 1e-6, "item {k}: the text starts at {}", text.origin.x);
    }
    // The counts the earlier frames carry, per level.
    let mut t = listed("Two\nThree\nFour", &[num(2), num(3), num(1)]);
    t.set_list_counts(ListCounts([4, 6, 0, 0, 0, 0, 0, 0, 0]));
    assert_eq!(marker_texts(&t), ["7.", "1.", "5."]);
    // The lines a deeper paragraph wraps to start at its left indent plus the level's 18 pt.
    let long = listed(LOREM, &[Some(ParaList::bulleted(Bullet::Dot).at_level(3))]);
    let lay = layout(db(), &long);
    assert!(lay.lines.len() > 2, "the paragraph wraps");
    assert!((lay.glyphs[lay.markers[0].glyphs.start].origin.x - 36.0).abs() < 1e-6);
    for (i, line) in lay.lines.iter().enumerate() {
        let first = lay.glyphs[line.glyph_start..line.glyph_end].iter().find(|g| g.len > 0).unwrap();
        assert!((first.origin.x - 54.0).abs() < 1e-6, "line {i} starts at {}", first.origin.x);
    }
    // Right to left: the bullet at level 2 ends 18 pt before the right edge.
    let rtl = |level| {
        let mut t = listed("שלום עולם", &[Some(ParaList::bulleted(Bullet::Dot).at_level(level))]);
        t.edit_paras(None, |p| p.justify = Justify::Auto);
        let lay = layout(db(), &t);
        let m = &lay.markers[0];
        m.glyphs.clone().find(|&i| i != m.tab).map(|i| lay.glyphs[i].origin.x + lay.glyphs[i].advance).unwrap()
    };
    assert!((rtl(1) - 200.0).abs() < 1e-6 && (rtl(2) - 182.0).abs() < 1e-6, "{} {}", rtl(1), rtl(2));
}

/// Are the Japanese craft-fonts faces built in? Tests of Japanese glyphs skip (and say so) when
/// they aren't: the bundled fonts have none, and [`db`] reads no system fonts.
fn japanese_fonts() -> bool {
    let built_in = CRAFT_FONTS.iter().any(|f| f.has_script("Jpan"));
    if !built_in {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a craft-fonts checkout to run it)");
    }
    built_in
}

#[test]
fn japanese_text_uses_the_craft_fonts_mincho_after_the_bundled_fonts() {
    if !japanese_fonts() {
        return;
    }
    let l = layout(db(), &point("日本語の文字", style(20.0)));
    assert_eq!(l.glyphs.len(), 6);
    assert!(l.glyphs.iter().all(|g| g.gid != 0 && !g.outline.elements().is_empty()), "real glyphs, no tofu");
    let face = db().face_covering('日').unwrap();
    assert!(face.family.contains("Mincho"), "document text falls back to a Mincho face: {}", face.family);
    assert!(CRAFT_FONTS.iter().any(|f| f.family == face.family));
    // Latin keeps the bundled fallback family.
    assert_eq!(db().face_covering('a').unwrap().family, FALLBACK_FAMILY);
}

/// Korean document text uses the supplied Hangul face without relying on installed fonts.
#[test]
fn korean_text_uses_nanum_gothic_without_changing_latin_fallback() {
    if !CRAFT_FONTS.iter().any(|f| f.family == "NanumGothic" && f.style == "Regular") {
        assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "NanumGothic is required");
        eprintln!("skipped: built without NanumGothic (set CRAFT_FONTS_DIR to a craft-fonts checkout that includes it)");
        return;
    }
    let nanum_web: Vec<_> = WEB_FONTS.iter().filter(|f| f.family == "NanumGothic" && f.style == "Regular").collect();
    assert_eq!(nanum_web.len(), 1, "NanumGothic is selected exactly once by the web font list");
    assert!(!nanum_web[0].startup && !nanum_web[0].demand, "NanumGothic is background-loaded");
    // The interface face the web build embeds. An older craft-fonts checkout may lack it.
    let biz = CRAFT_FONTS.iter().find(|f| f.family == "BIZ UDPGothic" && f.style == "Regular");
    let startup_faces: Vec<_> = WEB_FONTS
        .iter()
        .filter(|font| font.startup && !font.demand)
        .map(|font| {
            let face = CRAFT_FONTS
                .iter()
                .find(|face| face.family == font.family && face.style == font.style)
                .expect("every selected startup face is in the craft-fonts folder");
            crate::craft_fonts::font_of(face)
        })
        .collect();
    let db = FontDb::with_craft_fonts_for_test(biz.map(crate::craft_fonts::font_of).into_iter().chain(startup_faces).collect());
    db.set_system_fallback(false);
    assert!(db.face_covering('한').is_none(), "neither the embedded interface face nor a startup web font covers Hangul");
    let before = db.generation();
    for font in WEB_FONTS.iter().filter(|font| !font.startup && !font.demand) {
        let face = CRAFT_FONTS
            .iter()
            .find(|face| face.family == font.family && face.style == font.style)
            .expect("every selected background face is in the craft-fonts folder");
        let bytes = crate::craft_fonts::font_of(face).bytes().expect("selected background face unpacks");
        assert!(db.add_font(bytes.to_vec()) > 0, "selected background face registers");
    }
    assert_ne!(db.generation(), before, "the canvas can see the new font database generation");
    let hangul = db.face_covering('한').expect("the selected background face covers Hangul");
    assert_eq!(hangul.family, "NanumGothic", "the named face is available without installed fonts");
    assert!(hangul.covers('한'), "NanumGothic covers Hangul");
    // Whitespace glyphs correctly have no outline, so keep the regression focused on Hangul ink.
    let missing_family_style = CharStyle { font_family: "Noto Sans KR Missing Fixture 12677".into(), ..style(20.0) };
    let fallback = layout(&db, &point("한글문서", missing_family_style));
    assert!(!fallback.glyphs.is_empty());
    assert!(fallback.glyphs.iter().all(|g| g.gid != 0), "a missing Korean family still draws Hangul");
    assert!(fallback.glyphs.iter().all(|g| g.font_id == hangul.id()), "missing-family Hangul uses the selected NanumGothic face");
    assert!(fallback.glyphs.iter().all(|g| !g.outline.elements().is_empty()), "fallback glyphs have real outlines");
    assert_eq!(db.face_covering('a').unwrap().family, FALLBACK_FAMILY, "Latin keeps the existing fallback");
}

#[test]
fn all_supplied_craft_font_families_are_registered_without_system_fonts() {
    if CRAFT_FONTS.is_empty() {
        eprintln!("skipped: built without craft-fonts (set CRAFT_FONTS_DIR to a checkout)");
        return;
    }
    let db = FontDb::with_font_dirs(vec![]);
    // The faces the document font database loads: the tab-title face draws document tab titles
    // alone and is left out.
    for font in crate::craft_fonts::document_fonts() {
        let face = db.face(font.family, font.style).unwrap();
        assert_eq!(face.family, font.family, "{} {}", font.family, font.style);
    }
}

#[test]
fn japanese_text_lays_out_without_the_craft_fonts() {
    // Built either way, Japanese text lays out (as missing glyphs when no font has them).
    let l = layout(db(), &point("日本語の文字 abc", style(20.0)));
    assert_eq!(l.lines.len(), 1);
    assert!(l.glyphs.iter().all(|g| g.advance.is_finite()));
    if CRAFT_FONTS.is_empty() {
        assert!(db().families().iter().all(|f| !f.contains("Mincho") && !f.contains("Gothic")), "no Japanese font is bundled");
    }
}

#[test]
fn vertical_japanese_columns_have_upright_ink_and_edit_geometry() {
    if !japanese_fonts() {
        return;
    }
    let mut t = point("日本語\n縦書き", style(30.0));
    t.vertical = true;
    let l = layout(db(), &t);
    assert!(l.vertical);
    assert_eq!(l.lines.len(), 2);
    assert!(l.glyphs.iter().all(|g| g.gid != 0 && !g.outline.elements().is_empty()));
    assert!(l.glyphs[3].origin.x < l.glyphs[0].origin.x);
    assert!(l.glyphs[1].origin.y > l.glyphs[0].origin.y);
    for g in &l.glyphs {
        let p = g.origin + dir(g.angle) * (g.advance * 0.1);
        assert_eq!(hit_byte(&l, p), g.byte);
        let (a, b) = caret_position(&l, g.byte);
        assert!((a.y - b.y).abs() < 1e-6);
        assert!(a.x > b.x);
    }
    let selection = selection_quads(&l, 0, "日本語".len());
    assert_eq!(selection.len(), 1);
}

#[test]
fn vertical_area_type_wraps_into_columns_inside_the_frame() {
    let mut t = area("日本語日本語日本語", style(20.0), Rect::new(0.0, 0.0, 100.0, 65.0), Justify::Left);
    t.vertical = true;
    let l = layout(db(), &t);
    assert!(l.lines.len() > 1);
    assert!(l.glyphs.iter().all(|g| g.origin.x >= 0.0 && g.origin.x <= 100.0 && g.origin.y >= 0.0 && g.origin.y <= 65.0));
    assert!(l.glyphs[l.lines[1].glyph_start].origin.x < l.glyphs[0].origin.x);
}

/// Justified Japanese lines (no word spaces) spread the leftover room over the gaps between their
/// characters (JLREQ 3.8), not inside a Latin word; the last line of a paragraph stays set solid.
#[test]
fn justified_japanese_lines_spread_between_characters() {
    // The ideographs' advance in the fonts at hand, measured; five fit a line, 10 pt left over.
    let measure = layout(db(), &point("一", style(20.0)));
    let a = measure.glyphs[0].advance;
    let width = 5.0 * a + 10.0;
    let t = area("一二三四五六七", style(20.0), Rect::new(0.0, 0.0, width, 400.0), Justify::JustifyLeft);
    let l = layout(db(), &t);
    let first = &l.glyphs[l.lines[0].glyph_start..l.lines[0].glyph_end];
    assert_eq!(first.len(), 5);
    for w in first.windows(2) {
        assert!((w[1].origin.x - w[0].origin.x - (a + 2.5)).abs() < 0.01, "10 pt over 4 gaps");
    }
    let end = first.last().map(|g| g.origin.x + a).unwrap();
    assert!((end - width).abs() < 0.01, "the line reaches the frame's edge: {end} vs {width}");
    // The last line keeps its natural spacing.
    let last = &l.glyphs[l.lines[1].glyph_start..l.lines[1].glyph_end];
    assert!((last[1].origin.x - last[0].origin.x - a).abs() < 0.01);
    // A Latin word inside a Japanese line keeps its letters together; the gaps around it share.
    let t = area("一二ABC三四五六七八九十一二三", style(20.0), Rect::new(0.0, 0.0, 8.0 * a + 10.0, 400.0), Justify::JustifyLeft);
    let l = layout(db(), &t);
    let g = &l.glyphs[l.lines[0].glyph_start..l.lines[0].glyph_end];
    let at = g.iter().position(|g| g.byte == "一二".len()).unwrap();
    let solid =
        |k: usize| (g[k + 1].origin.x - g[k].origin.x - layout(db(), &point(&"ABC"[k - at..=k - at], style(20.0))).glyphs[0].advance).abs() < 0.01;
    assert!(solid(at) && solid(at + 1), "A–B–C set solid");
    assert!(g[at].origin.x - g[at - 1].origin.x > a + 0.1, "二–A takes its share");
}

/// Leading measured from em box top to em box top (Japanese layout's model): area type's first line
/// touches the frame's top; lines of one size are as far apart as with baseline-to-baseline leading;
/// with sizes mixed, a line's leading is the space below it (baseline leading: above it).
#[test]
fn em_box_top_leading_hangs_lines_from_the_line_above() {
    use vectorcraft_doc::{LeadingModel, TextRun};
    let st = |size: f64| CharStyle { size, leading: Some(size * 1.5), ..style(size) };
    let lay = |t: &TextObject, m: LeadingModel| {
        let mut t = t.clone();
        t.para.leading_model = m;
        layout(db(), &t)
    };
    // The em box top: 0.88 em above the baseline (fonts without vertical metrics).
    let top = |size: f64| 0.88 * size;
    let one_size = area("一行目\n二行目\n三行目", st(20.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
    let (roman, em) = (lay(&one_size, LeadingModel::RomanBaseline), lay(&one_size, LeadingModel::EmBoxTop));
    assert!((em.lines[0].baseline - top(20.0)).abs() < 0.01, "the first line's em box touches the top: {}", em.lines[0].baseline);
    assert!((roman.lines[0].baseline - em.lines[0].baseline).abs() > 0.5, "baseline leading keeps Area Type Options' first baseline");
    for l in [&roman, &em] {
        assert!((l.lines[1].baseline - l.lines[0].baseline - 30.0).abs() < 0.01 && (l.lines[2].baseline - l.lines[1].baseline - 30.0).abs() < 0.01);
    }
    // 40 pt over 20 pt (leading 60 and 30).
    let mut mixed = point("", st(40.0));
    mixed.runs = vec![TextRun { text: "大\n".into(), style: st(40.0), inline: None }, TextRun { text: "小".into(), style: st(20.0), inline: None }];
    let roman = lay(&mixed, LeadingModel::RomanBaseline);
    assert!((roman.lines[1].baseline - roman.lines[0].baseline - 30.0).abs() < 0.01, "the small line's leading, above it");
    let em = lay(&mixed, LeadingModel::EmBoxTop);
    let want = -top(40.0) + 60.0 + top(20.0);
    assert!(
        (em.lines[1].baseline - em.lines[0].baseline - want).abs() < 0.01,
        "the big line's leading, below it: {} vs {want}",
        em.lines[1].baseline - em.lines[0].baseline
    );
}

/// The leading model is a paragraph attribute: in "大 / 小 / 大 / 小" (40 pt over 20 pt) with
/// only the second paragraph top-to-top, its line hangs from the big line's em box (the big
/// line's leading, below it) while the fourth, baseline to baseline, takes its own leading above
/// it; in area type a top-to-top first paragraph puts its em box on the frame's top.
#[test]
fn leading_model_is_per_paragraph() {
    use vectorcraft_doc::{LeadingModel, ParaStyle, TextRun};
    let st = |size: f64| CharStyle { size, leading: Some(size * 1.5), ..style(size) };
    let model = |m: LeadingModel| ParaStyle { leading_model: m, ..ParaStyle::default() };
    let top = |size: f64| 0.88 * size;
    let mut t = point("", st(40.0));
    t.runs = vec![
        TextRun { text: "大\n".into(), style: st(40.0), inline: None },
        TextRun { text: "小\n".into(), style: st(20.0), inline: None },
        TextRun { text: "大\n".into(), style: st(40.0), inline: None },
        TextRun { text: "小".into(), style: st(20.0), inline: None },
    ];
    t.set_paragraph_styles(vec![
        model(LeadingModel::RomanBaseline),
        model(LeadingModel::EmBoxTop),
        model(LeadingModel::RomanBaseline),
        model(LeadingModel::RomanBaseline),
    ]);
    assert_eq!(t.paras.len(), 4);
    let l = layout(db(), &t);
    let gap = |i: usize| l.lines[i].baseline - l.lines[i - 1].baseline;
    let em = -top(40.0) + 60.0 + top(20.0);
    assert!((gap(1) - em).abs() < 0.01, "top to top: {} vs {em}", gap(1));
    assert!((gap(3) - 30.0).abs() < 0.01, "baseline to baseline: {}", gap(3));
    // Area type: only a top-to-top first paragraph moves the first line up to the frame's top.
    let mut a = area("一\n二", st(20.0), Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
    a.set_paragraph_styles(vec![model(LeadingModel::RomanBaseline), model(LeadingModel::EmBoxTop)]);
    let roman_first = layout(db(), &a).lines[0].baseline;
    a.set_paragraph_styles(vec![model(LeadingModel::EmBoxTop), model(LeadingModel::RomanBaseline)]);
    let em_first = layout(db(), &a);
    assert!((em_first.lines[0].baseline - top(20.0)).abs() < 0.01, "{}", em_first.lines[0].baseline);
    assert!((roman_first - em_first.lines[0].baseline).abs() > 0.5);
    assert!((em_first.lines[1].baseline - em_first.lines[0].baseline - 30.0).abs() < 0.01);
}

/// Character Alignment: a 20 pt character next to a 40 pt one lines its em box top, centre or
/// bottom up with the big one's (the em box from 0.12 em below the baseline to 0.88 em above it,
/// in fonts without vertical metrics), or stays on the baseline; in vertical type the same across
/// the column (top → right).
#[test]
fn character_alignment_lines_small_characters_up_with_the_largest_em_box() {
    use vectorcraft_doc::{CharAlign, TextRun};
    for vertical_type in [false, true] {
        let place = |a: CharAlign| {
            let mut t = point("", style(40.0));
            t.vertical = vertical_type;
            t.runs = vec![
                TextRun { text: "大".into(), style: style(40.0), inline: None },
                TextRun { text: "小".into(), style: CharStyle { char_align: a, ..style(20.0) }, inline: None },
            ];
            let l = layout(db(), &t);
            // How far the small character's origin sits above the big one's (to the right, vertical).
            let (big, small) = (l.glyphs[0].origin, l.glyphs[1].origin);
            if vertical_type { small.x - big.x } else { big.y - small.y }
        };
        let near = |a: f64, b: f64| (a - b).abs() < 0.01;
        assert!(near(place(CharAlign::RomanBaseline), 0.0), "vertical {vertical_type}");
        assert!(near(place(CharAlign::EmBoxTop), 0.88 * 20.0), "top: {}", place(CharAlign::EmBoxTop));
        assert!(near(place(CharAlign::EmBoxCenter), 0.38 * 20.0), "centre: {}", place(CharAlign::EmBoxCenter));
        assert!(near(place(CharAlign::EmBoxBottom), -0.12 * 20.0), "bottom: {}", place(CharAlign::EmBoxBottom));
    }
}

/// Character Alignment on the ICF: a 20 pt character next to a 40 pt one lines its ideographic
/// character face's top (right, vertical) or bottom (left) up with the big one's, which lies inside
/// the em box by the face's ICF margins. A face without ideographs has none (the ICF is the em
/// box). The Japanese faces need craft-fonts (skipped without them).
#[test]
fn character_alignment_on_the_icf_lines_small_characters_up_with_the_largest_face() {
    use vectorcraft_doc::{CharAlign, TextRun};
    let place = |family: &str, a: CharAlign, vertical_type: bool| {
        let st = |size: f64| CharStyle { font_family: family.into(), ..style(size) };
        let mut t = point("", st(40.0));
        t.vertical = vertical_type;
        t.runs = vec![
            TextRun { text: "大".into(), style: st(40.0), inline: None },
            TextRun { text: "小".into(), style: CharStyle { char_align: a, ..st(20.0) }, inline: None },
        ];
        let l = layout(db(), &t);
        let (big, small) = (l.glyphs[0].origin, l.glyphs[1].origin);
        if vertical_type { small.x - big.x } else { big.y - small.y }
    };
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    // No ideographs: the ICF is the em box.
    assert_eq!(db().face("Source Sans 3", "Regular").unwrap().icf_margins(), crate::IcfMargins::default());
    let Some(face) = db().face("Shippori Mincho", "Regular").filter(|f| f.family == "Shippori Mincho") else {
        assert!(std::env::var("CRAFT_FONTS_REQUIRED").as_deref() != Ok("1"), "Shippori Mincho is required");
        eprintln!("SKIPPED: character_alignment_on_the_icf_lines_small_characters_up_with_the_largest_face; needs Shippori Mincho");
        return;
    };
    let m = face.icf_margins();
    assert!([m.top, m.bottom, m.right, m.left].iter().all(|x| *x > 0.01 && *x < 0.2), "{m:?}");
    for vertical_type in [false, true] {
        let (top, bottom) = if vertical_type { (m.right, m.left) } else { (m.top, m.bottom) };
        // The big character's ICF top is `top` ems below its em box top: 20 pt of difference.
        let em_top = place("Shippori Mincho", CharAlign::EmBoxTop, vertical_type);
        let icf_top = place("Shippori Mincho", CharAlign::IcfTop, vertical_type);
        assert!(near(em_top - icf_top, top * 20.0), "vertical {vertical_type}: {em_top} {icf_top} {m:?}");
        let em_bottom = place("Shippori Mincho", CharAlign::EmBoxBottom, vertical_type);
        let icf_bottom = place("Shippori Mincho", CharAlign::IcfBottom, vertical_type);
        assert!(near(icf_bottom - em_bottom, bottom * 20.0), "vertical {vertical_type}: {em_bottom} {icf_bottom} {m:?}");
    }
}

/// The font height reference: 20 pt type that measures the cap height is set at the em size at
/// which the font's cap height (OS/2) is 20 pt, and the same for the x height and for the ideographic
/// character face's height (its width in vertical type); the em box keeps 20 pt to the em, and
/// so does every reference in a font without these values. Auto leading follows the em size,
/// and two runs that measure different heights each take their own em size.
#[test]
fn font_size_measures_the_font_height_reference() {
    use crate::test_fonts::{HEIGHT_CAP, HEIGHT_FAMILY, HEIGHT_ICF, HEIGHT_X, HEIGHTLESS_FAMILY, height_font};
    use vectorcraft_doc::FontHeightReference as R;
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(height_font(true).unwrap());
    db.add_font(height_font(false).unwrap());
    let st = |family: &str, r: R| CharStyle { font_family: family.into(), font_height_reference: r, ..style(20.0) };
    // The em size each glyph of `t` is drawn at (its transform's scale times 1,000 units).
    let ems = |t: &TextObject| layout(&db, t).glyphs.iter().map(|g| g.xf.determinant().abs().sqrt() * 1000.0).collect::<Vec<_>>();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let (cap, x) = (f64::from(HEIGHT_CAP) / 1000.0, f64::from(HEIGHT_X) / 1000.0);
    for vertical_type in [false, true] {
        for (r, h) in [(R::EmBox, 1.0), (R::CapHeight, cap), (R::XHeight, x), (R::IcfBox, HEIGHT_ICF)] {
            let mut t = point("Hx", st(HEIGHT_FAMILY, r));
            t.vertical = vertical_type;
            assert_eq!(ems(&t).len(), 2, "{r:?} vertical {vertical_type}");
            assert!(ems(&t).iter().all(|e| near(*e, 20.0 / h)), "{r:?} vertical {vertical_type}: {:?}", ems(&t));
            t.runs[0].style.font_family = HEIGHTLESS_FAMILY.into();
            assert_eq!(ems(&t).len(), 2, "{r:?} without the value, vertical {vertical_type}");
            assert!(ems(&t).iter().all(|e| near(*e, 20.0)), "{r:?} without the value, vertical {vertical_type}: {:?}", ems(&t));
        }
    }
    let face = db.face(HEIGHT_FAMILY, "Regular").unwrap();
    assert_eq!(face.font_height(R::CapHeight, false), Some(cap));
    assert_eq!(db.face(HEIGHTLESS_FAMILY, "Regular").unwrap().font_height(R::XHeight, false), None);
    // Auto leading: 120% of the em size the line is set at.
    let lines = layout(&db, &point("H\nH", st(HEIGHT_FAMILY, R::CapHeight))).lines;
    assert!(near(lines[1].baseline - lines[0].baseline, 1.2 * 20.0 / cap), "{lines:?}");
    // One run at the em box, the next at the cap height.
    let mut t = point("H", st(HEIGHT_FAMILY, R::EmBox));
    t.runs.push(TextRun { text: "H".into(), style: st(HEIGHT_FAMILY, R::CapHeight), inline: None });
    let set = ems(&t);
    assert!(set.len() == 2 && near(set[0], 20.0) && near(set[1], 20.0 / cap), "{set:?}");
}

/// A font height outside 0.1 to 2 ems is not used: 20 pt type that measures a font's 2.5 em cap
/// height or its 0.05 em x height is set at 20 pt to the em.
#[test]
fn a_font_height_outside_a_tenth_to_two_ems_measures_the_em_box() {
    use crate::test_fonts::{HEIGHT_OUTSIDE_FAMILY, height_outside_font};
    use vectorcraft_doc::FontHeightReference as R;
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(height_outside_font().unwrap());
    let face = db.face(HEIGHT_OUTSIDE_FAMILY, "Regular").unwrap();
    for r in [R::CapHeight, R::XHeight] {
        assert_eq!(face.font_height(r, false), None, "{r:?}");
        let st = CharStyle { font_family: HEIGHT_OUTSIDE_FAMILY.into(), font_height_reference: r, ..style(20.0) };
        let ems = layout(&db, &point("Hx", st)).glyphs.iter().map(|g| g.xf.determinant().abs().sqrt() * 1000.0).collect::<Vec<_>>();
        assert!(!ems.is_empty() && ems.iter().all(|e| (e - 20.0).abs() < 1e-6), "{r:?}: {ems:?}");
    }
}

/// Burasagari leaves Latin punctuation alone: in a measure of exactly "abcd", the full stop of
/// "abcd. ef" doesn't hang with Standard or Forced (the line breaks as it does with None), and a
/// Latin line ending in a full stop isn't shortened by Forced.
#[test]
fn burasagari_leaves_latin_commas_and_full_stops_inside_the_line() {
    use vectorcraft_doc::Burasagari;
    let measure = width(&point("abcd", style(20.0)));
    let lay = |text: &str, b: Burasagari| {
        let mut t = area(text, style(20.0), Rect::new(0.0, 0.0, measure + 0.01, 400.0), Justify::JustifyLeft);
        t.para.burasagari = b;
        layout(db(), &t).glyphs.iter().map(|g| (g.line, (g.origin.x * 100.0).round())).collect::<Vec<_>>()
    };
    for text in ["abcd. ef", "a b. efgh", "ab, cd, efgh"] {
        let none = lay(text, Burasagari::None);
        for b in [Burasagari::Standard, Burasagari::Forced] {
            assert_eq!(lay(text, b), none, "{text} {b:?}");
        }
    }
}

/// Optical Margin Alignment hangs the glyphs at a line's ends outside its margins: wholly for a
/// quotation mark, hyphen, full stop or comma, by half for an em dash, by a tenth of the advance
/// for an A, at the left of a left-aligned line, at the right of a right-aligned line, and at
/// both ends of centered and justified lines. A full stop and the closing quotation mark after it
/// hang together. Off, the lines are placed as before.
#[test]
fn optical_margin_alignment_hangs_punctuation_and_letter_edges_outside_the_margins() {
    let frame = Rect::new(0.0, 0.0, 300.0, 400.0);
    let lay = |text: &str, justify: Justify, on: bool| {
        let mut t = area(text, style(20.0), frame, justify);
        t.optical_margin = on;
        layout(db(), &t).glyphs
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let end = |g: &PositionedGlyph| g.origin.x + g.advance;
    // Left aligned: the opening quotation mark hangs wholly, so the H starts at the edge.
    let (on, off) = (lay("“Hello” there", Justify::Left, true), lay("“Hello” there", Justify::Left, false));
    assert!(near(off[0].origin.x, 0.0) && near(on[1].origin.x, 0.0), "{} {}", off[0].origin.x, on[1].origin.x);
    assert!(near(on[0].origin.x, -on[0].advance) && on[0].advance > 1.0);
    // An em dash hangs by half its advance.
    let dash = lay("—ab", Justify::Left, true);
    assert!(near(dash[0].origin.x, -0.5 * dash[0].advance) && dash[0].advance > 1.0, "{}", dash[0].origin.x);
    // An A hangs by a tenth of its advance; a letter of no class doesn't hang.
    let a = lay("AVA", Justify::Left, true);
    assert!(near(a[0].origin.x, -0.1 * a[0].advance), "{}", a[0].origin.x);
    let v = lay("van", Justify::Left, true);
    assert!(near(v[0].origin.x, -0.1 * v[0].advance), "{}", v[0].origin.x);
    assert!(near(lay("Hello", Justify::Left, true)[0].origin.x, 0.0));
    assert!(near(lay("and", Justify::Left, true)[0].origin.x, 0.0));
    // A line of one glyph doesn't hang.
    assert!(near(lay(".", Justify::Left, true)[0].origin.x, 0.0));
    // Right aligned: the full stop hangs wholly at the right; with a closing quotation mark after
    // it, both do.
    let (on, off) = (lay("Hello there.", Justify::Right, true), lay("Hello there.", Justify::Right, false));
    let n = on.len();
    assert!(near(end(&off[n - 1]), 300.0) && near(on[n - 1].origin.x, 300.0), "{} {}", end(&off[n - 1]), on[n - 1].origin.x);
    let on = lay("Say “hi.”", Justify::Right, true);
    let n = on.len();
    assert!(near(on[n - 2].origin.x, 300.0) && near(end(&on[n - 3]), 300.0), "{}", on[n - 2].origin.x);
    // At a line's start, a single quotation mark followed by a double one hangs with it.
    assert!(near(lay("‘“Hi", Justify::Left, true)[2].origin.x, 0.0));
    // A right-aligned line doesn't hang at its left, nor a left-aligned one at its right.
    assert!(near(lay("“Hello", Justify::Right, true).last().map_or(0.0, end), 300.0));
    assert!(near(lay("Hello.", Justify::Left, true)[0].origin.x, 0.0));
    // Centered: the letters between the hanging hyphens are centered in the frame.
    let on = lay("-ab-", Justify::Center, true);
    assert!(near((on[1].origin.x + end(&on[2])) * 0.5, 150.0), "{on:?}");
    let off = lay("-ab-", Justify::Center, false);
    assert!(near((off[0].origin.x + end(&off[3])) * 0.5, 150.0));
    // Justified: both hyphens hang and the words fill the frame between them.
    let on = lay("-ab cd-", Justify::JustifyAll, true);
    let n = on.len();
    assert!(near(on[1].origin.x, 0.0) && near(on[n - 1].origin.x, 300.0), "{} {}", on[1].origin.x, on[n - 1].origin.x);
    let off = lay("-ab cd-", Justify::JustifyAll, false);
    assert!(near(off[0].origin.x, 0.0) && near(end(&off[n - 1]), 300.0));
    // A line without spaces is justified between its letters, not next to the hanging marks.
    for text in ["“Hi”", "“Hi.”", "“漢字”"] {
        let on = lay(text, Justify::JustifyAll, true);
        let n = on.len();
        // The glyphs that hang at the right: the closing mark, and the full stop before it.
        let right = if text.contains('.') { 2 } else { 1 };
        assert!(near(on[1].origin.x, 0.0) && near(end(&on[n - 1 - right]), 300.0), "{text}: {on:?}");
    }
    // Letters that hang by part of their width keep their gaps: the line still fills the frame.
    let a = lay("AVA", Justify::JustifyAll, true);
    assert!(near(end(&a[2]), 300.0 + 0.1 * a[2].advance), "{}", end(&a[2]));
    // Point type hangs at its anchor.
    let mut t = point("“Hi", style(20.0));
    t.optical_margin = true;
    let l = layout(db(), &t);
    assert!(near(l.glyphs[1].origin.x, 0.0) && l.glyphs[0].origin.x < -1.0, "{:?}", l.glyphs[0].origin);
    // Vertical type: the letter after the quotation mark takes the mark's place at the column's top.
    let vertical = |on: bool| {
        let mut t = area("“Hello", style(20.0), frame, Justify::Left);
        (t.vertical, t.optical_margin) = (true, on);
        layout(db(), &t).glyphs
    };
    let (on, off) = (vertical(true), vertical(false));
    assert!((on[1].origin - off[0].origin).hypot() < 1e-6, "{:?} {:?}", on[1].origin, off[0].origin);
}

/// Right-to-left paragraphs hang at the margins their alignment places their lines against: Auto
/// and right-aligned lines hang at the right, left-aligned lines hang at the left, and justified
/// lines hang at both. The line is read from right to left, so `."` ending it hangs both glyphs at its left, and `".`
/// starting it hangs only the quotation mark at its right. Roman Hanging Punctuation hangs them
/// the same way. In vertical type the characters run from the top down, and the pair is read
/// from the top.
#[test]
fn optical_margin_alignment_hangs_right_to_left_paragraphs() {
    let frame = Rect::new(0.0, 0.0, 300.0, 400.0);
    let object = |text: &str, justify: Justify, on: bool| {
        let mut t = area(text, style(20.0), frame, justify);
        t.optical_margin = on;
        t
    };
    let lay = |text: &str, justify: Justify, on: bool| layout(db(), &object(text, justify, on)).glyphs;
    let at = |glyphs: &[PositionedGlyph], b: usize| glyphs.iter().find(|g| g.byte == b).cloned().unwrap();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let end = |g: &PositionedGlyph| g.origin.x + g.advance;
    let alef = 'א'.len_utf8();
    // Auto aligns the line at the right: the opening quotation mark (logically first, drawn at the
    // right end) hangs wholly past the right edge, and the letter after it ends at the edge.
    let text = "\"שלום\" עולם";
    let (on, off) = (lay(text, Justify::Auto, true), lay(text, Justify::Auto, false));
    assert!(off.iter().all(|g| g.rtl) && near(end(&at(&off, 0)), 300.0), "{off:?}");
    assert!(near(at(&on, 0).origin.x, 300.0) && at(&on, 0).advance > 1.0, "{:?}", at(&on, 0).origin);
    assert!(near(end(&at(&on, 1)), 300.0), "{}", end(&at(&on, 1)));
    // Left aligned: the full stop ending the line is drawn at its left and hangs there.
    let text = "שלום, עולם.";
    let stop = text.len() - 1;
    let (on, off) = (lay(text, Justify::Left, true), lay(text, Justify::Left, false));
    assert!(near(off[0].origin.x, 0.0) && near(at(&on, stop).origin.x, -at(&on, stop).advance), "{:?}", at(&on, stop).origin);
    // Justified: `."` ending the line hangs both glyphs at the left; the right end doesn't hang.
    let text = "שלום עולם.\"";
    let (quote, stop) = (text.len() - 1, text.len() - 2);
    let on = lay(text, Justify::JustifyAll, true);
    let (q, s) = (at(&on, quote), at(&on, stop));
    assert!(near(q.origin.x, -q.advance - s.advance) && near(s.origin.x, -s.advance), "{:?} {:?}", q.origin, s.origin);
    assert!(near(end(&at(&on, 0)), 300.0), "{}", end(&at(&on, 0)));
    // A justified line of one word, spread between its letters: the opening quotation mark hangs
    // wholly past the right edge, the letter after it ends at the edge, and the last letter starts
    // at the left edge.
    let on = lay("\"שלום", Justify::JustifyAll, true);
    let mem = 1 + 3 * alef;
    assert!(near(at(&on, 0).origin.x, 300.0) && near(end(&at(&on, 1)), 300.0), "{:?} {:?}", at(&on, 0).origin, at(&on, 1).origin);
    assert!(near(at(&on, mem).origin.x, 0.0), "{:?}", at(&on, mem).origin);
    // `".` starting a right-aligned line: the quotation mark hangs and the full stop doesn't.
    let on = lay("\".שלום", Justify::Right, true);
    assert!(near(at(&on, 0).origin.x, 300.0) && near(end(&at(&on, 1)), 300.0), "{:?} {:?}", at(&on, 0).origin, at(&on, 1).origin);
    // A wrapped left-aligned line: the comma ending it hangs, and the space after it stays to its left.
    let first = width(&point("אבגד, ", style(20.0)));
    let mut t = area("אבגד, הוזח", style(20.0), Rect::new(0.0, 0.0, first + 1.0, 400.0), Justify::Left);
    t.optical_margin = true;
    let l = layout(db(), &t);
    let (comma, space) = (at(&l.glyphs, 4 * alef), at(&l.glyphs, 4 * alef + 1));
    assert!(l.lines.len() == 2 && near(comma.origin.x, -comma.advance), "{:?} {:?}", l.lines, comma.origin);
    assert!(near(end(&space), comma.origin.x), "{:?} {:?}", space.origin, comma.origin);
    // Point type: Auto grows the line left from its anchor, and the opening quotation mark hangs
    // to the right of the anchor.
    let mut t = point("\"שלום", style(20.0));
    (t.para.justify, t.optical_margin) = (Justify::Auto, true);
    let l = layout(db(), &t);
    assert!(near(at(&l.glyphs, 0).origin.x, 0.0) && near(end(&at(&l.glyphs, 1)), 0.0), "{:?}", at(&l.glyphs, 0).origin);
    // Roman Hanging Punctuation hangs the full stop the same way.
    let mut t = area("שלום, עולם.", style(20.0), frame, Justify::Left);
    t.para.roman_hanging = true;
    let l = layout(db(), &t);
    let stop = "שלום, עולם".len();
    assert!(near(at(&l.glyphs, stop).origin.x, -at(&l.glyphs, stop).advance), "{:?}", at(&l.glyphs, stop).origin);
    // Vertical type: the letter after the quotation mark takes the mark's place at the column's top.
    let vertical = |text: &str, justify: Justify, on: bool| {
        let mut t = object(text, justify, on);
        t.vertical = true;
        layout(db(), &t).glyphs
    };
    let (on, off) = (vertical("\"שלום", Justify::Left, true), vertical("\"שלום", Justify::Left, false));
    assert!((at(&on, 1).origin - at(&off, 0).origin).hypot() < 1e-6, "{:?} {:?}", at(&on, 1).origin, at(&off, 0).origin);
    // …and `."` ending a line at the column's bottom hangs both glyphs there.
    let text = "שלום.\"";
    let (on, off) = (vertical(text, Justify::Right, true), vertical(text, Justify::Right, false));
    let (stop, mem) = (text.len() - 2, text.len() - 2 - alef);
    let shift = at(&off, stop).advance + at(&off, stop + 1).advance;
    assert!(near((at(&on, mem).origin - at(&off, mem).origin).hypot(), shift), "{:?} {:?}", at(&on, mem).origin, at(&off, mem).origin);
}

/// Roman Hanging Punctuation (a paragraph attribute) hangs the punctuation Optical Margin
/// Alignment hangs, by the same amounts, and no letters; only the paragraphs that have it hang.
#[test]
fn roman_hanging_punctuation_hangs_punctuation_but_not_letters() {
    let frame = Rect::new(0.0, 0.0, 300.0, 400.0);
    let lay = |text: &str, justify: Justify, on: bool| {
        let mut t = area(text, style(20.0), frame, justify);
        t.para.roman_hanging = on;
        layout(db(), &t).glyphs
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let end = |g: &PositionedGlyph| g.origin.x + g.advance;
    // Left aligned: the opening quotation mark hangs wholly.
    let on = lay("“Hello” there", Justify::Left, true);
    assert!(near(on[1].origin.x, 0.0) && near(on[0].origin.x, -on[0].advance) && on[0].advance > 1.0, "{:?}", on[0].origin);
    // An em dash hangs by half its advance.
    let dash = lay("—ab", Justify::Left, true);
    assert!(near(dash[0].origin.x, -0.5 * dash[0].advance), "{}", dash[0].origin.x);
    // Letters don't hang, where Optical Margin Alignment hangs an A by a tenth.
    assert!(near(lay("AVA", Justify::Left, true)[0].origin.x, 0.0));
    // Right aligned: the full stop and the closing quotation mark after it hang at the right.
    let r = lay("“Hi.”", Justify::Right, true);
    assert!(near(end(&r[2]), 300.0), "{}", end(&r[2]));
    // Justified: a hyphen at each end hangs, the words fill the frame between them.
    let j = lay("-ab cd-", Justify::JustifyAll, true);
    let n = j.len();
    assert!(near(j[1].origin.x, 0.0) && near(j[n - 1].origin.x, 300.0), "{} {}", j[1].origin.x, j[n - 1].origin.x);
    // Off: nothing hangs.
    assert!(near(lay("“Hello” there", Justify::Left, false)[0].origin.x, 0.0));
    // Per paragraph: the second paragraph, without it, doesn't hang.
    let mut t = area("“One\n“Two", style(20.0), frame, Justify::Left);
    let mut first = t.para.clone();
    first.roman_hanging = true;
    t.set_paragraph_styles(vec![first, t.para.clone()]);
    let l = layout(db(), &t);
    let at = |b: usize| l.glyphs.iter().find(|g| g.byte == b).unwrap().origin.x;
    assert!(at(0) < -1.0, "first paragraph hangs: {}", at(0));
    assert!(near(at("“One\n".len()), 0.0), "second doesn't: {}", at("“One\n".len()));
}

/// Type on a path hangs at its brackets, measured along the path: a left-aligned line at the
/// start bracket, a right-aligned line at the end bracket, a centered line at both, and the
/// justified alignments where they place the line. A mark hanging past the end bracket doesn't
/// overflow. A hang never takes a glyph off an open path's ends, nor past the other bracket of a
/// closed path. Right-to-left type hangs at the bracket Auto places it at and is read from right to
/// left. Roman Hanging Punctuation hangs path type the same way, without the letters.
#[test]
fn optical_margin_alignment_hangs_type_on_a_path_at_its_brackets() {
    // A straight path along y = 50 from x = 0 to 500: distance along it is x.
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((500.0, 50.0));
    let path = PathData::from_bezpath(&line);
    let on_path = |text: &str, justify: Justify, start: f64, end: Option<f64>, on: bool| {
        let mut t = point(text, style(20.0));
        t.kind = TextKind::OnPath { path: path.clone(), start, end };
        t.para.justify = justify;
        t.optical_margin = on;
        t
    };
    let lay = |text: &str, justify: Justify, on: bool| layout(db(), &on_path(text, justify, 0.1, Some(0.9), on));
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    let end = |g: &PositionedGlyph| g.origin.x + g.advance;
    // Left aligned: the opening quotation mark hangs wholly before the start bracket (x = 50).
    let (on, off) = (lay("“Hello", Justify::Left, true), lay("“Hello", Justify::Left, false));
    assert!(near(off.glyphs[0].origin.x, 50.0) && near(on.glyphs[1].origin.x, 50.0), "{:?}", on.glyphs[1].origin);
    assert!(near(on.glyphs[0].origin.x, 50.0 - on.glyphs[0].advance) && on.glyphs[0].advance > 1.0);
    // Auto, Justify All and Justify with Last Line Aligned Left place the line at the start bracket
    // and hang there too.
    for justify in [Justify::Auto, Justify::JustifyAll, Justify::JustifyLeft] {
        assert!(near(lay("“Hello", justify, true).glyphs[1].origin.x, 50.0), "{justify:?}");
    }
    // Right aligned: the full stop hangs past the end bracket (x = 450) without overflowing.
    for justify in [Justify::Right, Justify::JustifyRight] {
        let (on, off) = (lay("Hello there.", justify, true), lay("Hello there.", justify, false));
        let n = on.glyphs.len();
        assert!(near(end(&off.glyphs[n - 1]), 450.0) && near(on.glyphs[n - 1].origin.x, 450.0), "{justify:?}: {:?}", on.glyphs[n - 1].origin);
        assert!(!on.overflow);
    }
    // A right-aligned line doesn't hang at its start, nor a left-aligned one at its end.
    assert!(near(lay("“Hello", Justify::Right, true).glyphs.last().map_or(0.0, end), 450.0));
    assert!(near(lay("Hello.", Justify::Left, true).glyphs[0].origin.x, 50.0));
    // Centered: the letters between the hanging hyphens are centered between the brackets.
    for justify in [Justify::Center, Justify::JustifyCenter] {
        let on = lay("-ab-", justify, true).glyphs;
        assert!(near((on[1].origin.x + end(&on[2])) * 0.5, 250.0), "{justify:?}: {on:?}");
    }
    // The hanging full stop is room: a line that overflows by part of its full stop fits with it.
    let wide = lay("Hello.", Justify::Left, false).glyphs;
    let w: f64 = wide.iter().map(|g| g.advance).sum();
    let tight = |on: bool| layout(db(), &on_path("Hello.", Justify::Left, 0.1, Some((50.0 + w - 0.5 * wide[5].advance) / 500.0), on));
    let (on, off) = (tight(true), tight(false));
    assert!(off.overflow && off.glyphs.len() == 5, "{} {}", off.overflow, off.glyphs.len());
    assert!(!on.overflow && on.glyphs.len() == 6, "{} {}", on.overflow, on.glyphs.len());
    // Only the glyphs that hang take that room: a letter ending past the end bracket by less than
    // the overset story's last full stop still overflows.
    let story = lay("Hello there.", Justify::Left, false).glyphs;
    let past = (end(&story[3]) - 0.5 * story[11].advance) / 500.0;
    let overset = |on: bool| layout(db(), &on_path("Hello there.", Justify::Left, 0.1, Some(past), on));
    assert!(overset(true).overflow && overset(true).glyphs.len() == 3, "{}", overset(true).glyphs.len());
    assert_eq!(overset(false).glyphs.len(), 3);
    // A hang stops at an open path's first point: no glyph is held there.
    let at_start = |on: bool| layout(db(), &on_path("“Hello", Justify::Left, 0.0, None, on)).glyphs;
    assert!(near(at_start(true)[0].origin.x, 0.0) && near(at_start(true)[1].origin.x, at_start(false)[1].origin.x));
    let quote = at_start(false)[0].advance;
    let part = layout(db(), &on_path("“Hello", Justify::Left, 0.5 * quote / 500.0, None, true)).glyphs;
    assert!(near(part[0].origin.x, 0.0), "cut to the room before the bracket: {:?}", part[0].origin);
    // Vertical type on the path: the letter after the quotation mark takes the mark's place.
    let vertical = |on: bool| {
        let mut t = on_path("“Hello", Justify::Left, 0.1, Some(0.9), on);
        t.vertical = true;
        layout(db(), &t).glyphs
    };
    let (on, off) = (vertical(true), vertical(false));
    assert!((on[1].origin - off[0].origin).hypot() < 1e-6 && (on[0].origin - off[0].origin).hypot() > 1.0, "{:?} {:?}", on[1].origin, off[0].origin);
    // With Spacing on a curve, the letter after the hanging quotation mark still starts at the
    // bracket: the rest of the line is drawn as the same text without the mark.
    let mut curve = BezPath::new();
    curve.move_to((20.0, 150.0));
    curve.curve_to((60.0, 40.0), (140.0, 40.0), (180.0, 150.0));
    let spaced = |text: &str, on: bool| {
        let mut t = point(text, style(20.0));
        t.kind = TextKind::OnPath { path: PathData::from_bezpath(&curve), start: 0.2, end: None };
        (t.path_spacing, t.optical_margin) = (12.0, on);
        layout(db(), &t).glyphs.iter().map(|g| (g.origin, g.angle)).collect::<Vec<_>>()
    };
    let (on, off) = (spaced("“Hello", true), spaced("Hello", false));
    assert!(on.len() == 6 && on[1..].iter().zip(&off).all(|(a, b)| (a.0 - b.0).hypot() < 1e-6 && (a.1 - b.1).abs() < 1e-6), "{on:?} {off:?}");
    // A closed path whose brackets take all of it leaves no room to hang.
    let circle = PathData::from_bezpath(&kurbo::Circle::new((0.0, 0.0), 100.0).to_path(0.1));
    let round = |on: bool| {
        let mut t = point("“Around the circle”", style(14.0));
        t.kind = TextKind::OnPath { path: circle.clone(), start: 0.0, end: None };
        t.optical_margin = on;
        layout(db(), &t).glyphs.iter().map(|g| g.origin).collect::<Vec<_>>()
    };
    assert_eq!(round(true), round(false));
    // On a closed path whose brackets leave a stretch narrower than a quotation mark, a
    // right-aligned line hangs its closing mark into that stretch; its opening mark doesn't take it.
    let mut square = BezPath::new();
    square.move_to((0.0, 0.0));
    square.line_to((500.0, 0.0));
    square.line_to((500.0, 10.0));
    square.line_to((0.0, 10.0));
    square.close_path();
    let square = PathData::from_bezpath(&square);
    let gap = 0.5 * quote;
    let closed = |justify: Justify, on: bool| {
        // 1,020 pt round; the brackets are at 102 and at 102 - gap on the top side.
        let mut t = on_path("“Hi”", justify, 0.1, None, on);
        t.kind = TextKind::OnPath { path: square.clone(), start: 0.1, end: Some((102.0 - gap) / 1020.0) };
        layout(db(), &t).glyphs
    };
    let (on, off) = (closed(Justify::Right, true), closed(Justify::Right, false));
    assert!(near(off.last().map_or(0.0, end), 102.0 - gap) && near(on.last().map_or(0.0, end), 102.0), "{on:?}");
    // Centered, each mark hangs into half of it, and the line stays where it was.
    let origins = |on: bool| closed(Justify::Center, on).iter().map(|g| g.origin).collect::<Vec<_>>();
    let (on, off) = (origins(true), origins(false));
    assert!(on.iter().zip(&off).all(|(a, b)| (*a - *b).hypot() < 1e-6), "{on:?} {off:?}");
    // Right-to-left type on a path hangs too. Auto places it at the end bracket, where its opening
    // quotation mark, drawn last, hangs wholly past the bracket.
    let (on, off) = (lay("\"שלום\" עולם", Justify::Auto, true), lay("\"שלום\" עולם", Justify::Auto, false));
    let n = on.glyphs.len();
    assert!(near(end(&off.glyphs[n - 1]), 450.0) && near(on.glyphs[n - 1].origin.x, 450.0), "{:?}", on.glyphs[n - 1].origin);
    assert!(!on.overflow);
    // The line is read from right to left: left aligned, `."` ending it hangs both glyphs before the
    // start bracket.
    let (on, off) = (lay("עולם.\"", Justify::Left, true), lay("עולם.\"", Justify::Left, false));
    assert!(near(off.glyphs[0].origin.x, 50.0) && near(on.glyphs[2].origin.x, 50.0), "{:?}", on.glyphs[2].origin);
    // On a closed path, Auto right-to-left type takes the stretch past the end bracket first, as
    // right-aligned type does.
    let closed_rtl = |on: bool| {
        let mut t = on_path("\"שלום\"", Justify::Auto, 0.1, None, on);
        t.kind = TextKind::OnPath { path: square.clone(), start: 0.1, end: Some((102.0 - gap) / 1020.0) };
        layout(db(), &t).glyphs
    };
    let (on, off) = (closed_rtl(true), closed_rtl(false));
    assert!(near(off.last().map_or(0.0, end), 102.0 - gap) && near(on.last().map_or(0.0, end), 102.0), "{on:?}");
    // Vertical type on a path whose paragraph runs right to left reads from the top: the letter
    // after the quotation mark takes the mark's place.
    let vertical_rtl = |on: bool| {
        let mut t = on_path("\"שלום", Justify::Left, 0.1, Some(0.9), on);
        t.vertical = true;
        layout(db(), &t).glyphs
    };
    let (on, off) = (vertical_rtl(true), vertical_rtl(false));
    assert!((on[1].origin - off[0].origin).hypot() < 1e-6 && (on[0].origin - off[0].origin).hypot() > 1.0, "{:?} {:?}", on[1].origin, off[0].origin);
    // Roman Hanging Punctuation hangs the quotation mark and no letters.
    let roman = |text: &str| {
        let mut t = on_path(text, Justify::Left, 0.1, Some(0.9), false);
        t.para.roman_hanging = true;
        layout(db(), &t).glyphs
    };
    assert!(near(roman("“Hello")[1].origin.x, 50.0) && near(roman("AVA")[0].origin.x, 50.0));
    assert!(near(lay("AVA", Justify::Left, true).glyphs[0].origin.x, 50.0 - 0.1 * lay("AVA", Justify::Left, true).glyphs[0].advance));
}

/// With craft-fonts and no installed fonts (the web), Thai is set in Noto Sans Thai, not as empty
/// boxes. Skipped when built without craft-fonts or with a checkout that has no Thai font.
#[test]
fn thai_without_installed_fonts_takes_the_craft_fonts_thai_font() {
    if !crate::CRAFT_FONTS.iter().any(|f| f.has_script("Thai")) {
        eprintln!("skipping: no Thai font in craft-fonts (set CRAFT_FONTS_DIR to a checkout that has one)");
        return;
    }
    let l = layout(db(), &point("ภาษาไทย", style(20.0)));
    assert!(!l.glyphs.is_empty() && l.glyphs.iter().all(|g| g.gid != 0), "no .notdef");
    let families: Vec<String> = l.glyphs.iter().filter_map(|g| db().face_by_id(g.font_id)).map(|f| f.family.clone()).collect();
    assert!(families.iter().all(|f| f == "Noto Sans Thai"), "{families:?}");
}

/// Thai is written without spaces between words: area type breaks its lines between words (as a
/// model of Thai words finds them), never inside a word nor before a vowel or tone mark.
#[test]
fn thai_lines_break_between_words() {
    let text = "สวัสดีครับ ภาษาไทยง่ายนิดเดียว";
    // Narrower than the shortest words: each line holds one word.
    let l = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 70.0, 2000.0), Justify::Left));
    let lines: Vec<&str> = l.lines.iter().map(|ln| &text[ln.start..ln.end]).collect();
    assert!(lines.len() >= 3, "{lines:?}");
    // Its words: สวัสดี ครับ, ภาษา ไทย ง่าย นิดเดียว ("hello", "the Thai language is very easy").
    let words = ["สวัสดี", "ครับ ", "ภาษา", "ไทย", "ง่าย", "นิดเดียว"];
    let ends: Vec<usize> = words
        .iter()
        .scan(0, |at, w| {
            *at += w.len();
            Some(*at)
        })
        .collect();
    assert_eq!(ends.last(), Some(&text.len()));
    for ln in &l.lines {
        assert!(ends.contains(&ln.end), "a line ends inside a word: {lines:?}");
    }
    for w in l.lines.windows(2) {
        assert_eq!(w[0].end, w[1].start, "lines tile the text");
    }
    let mark = |c: char| matches!(c, '\u{0E31}' | '\u{0E34}'..='\u{0E3A}' | '\u{0E47}'..='\u{0E4E}');
    assert!(lines.iter().all(|s| s.chars().next().is_some_and(|c| !mark(c))), "a line starts with a mark: {lines:?}");
}

/// Lao is written without spaces between words too: area type breaks its lines between words,
/// never inside a word nor before a vowel or tone mark.
#[test]
fn lao_lines_break_between_words() {
    let text = "ສະບາຍດີ ພາສາລາວ";
    let l = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 40.0, 2000.0), Justify::Left));
    let lines: Vec<&str> = l.lines.iter().map(|ln| &text[ln.start..ln.end]).collect();
    assert!(lines.len() >= 3, "{lines:?}");
    // Its words: ສະບາຍ ດີ, ພາສາ ລາວ ("hello", as "well" and "good"; "the Lao language").
    let words = ["ສະບາຍ", "ດີ ", "ພາສາ", "ລາວ"];
    let ends: Vec<usize> = words
        .iter()
        .scan(0, |at, w| {
            *at += w.len();
            Some(*at)
        })
        .collect();
    assert_eq!(ends.last(), Some(&text.len()));
    for ln in &l.lines {
        assert!(ends.contains(&ln.end), "a line ends inside a word: {lines:?}");
    }
    for w in l.lines.windows(2) {
        assert_eq!(w[0].end, w[1].start, "lines tile the text");
    }
    let mark = |c: char| matches!(c, '\u{0EB1}' | '\u{0EB4}'..='\u{0EBC}' | '\u{0EC8}'..='\u{0ECE}');
    assert!(lines.iter().all(|s| s.chars().next().is_some_and(|c| !mark(c))), "a line starts with a mark: {lines:?}");
}

/// The desktop's dictionaries keep loanwords whole that a smaller model splits: โปรแกรม
/// ("program").
#[test]
fn thai_loanwords_stay_whole() {
    let text = "ยินดีต้อนรับสู่โปรแกรมวาดภาพเวกเตอร์";
    let l = layout(db(), &area(text, style(12.0), Rect::new(0.0, 0.0, 70.0, 2000.0), Justify::Left));
    let lines: Vec<&str> = l.lines.iter().map(|ln| &text[ln.start..ln.end]).collect();
    // No line ends inside the word, whatever the Thai font's widths put beside it.
    let word = text.find("โปรแกรม").unwrap();
    assert!(lines.len() > 1, "70 pt wraps the sentence: {lines:?}");
    assert!(lines.iter().any(|ln| ln.contains("โปรแกรม")), "one line holds the word: {lines:?}");
    // test-lint: allow all-unguarded lines, asserted above, holds the text of each line
    assert!(l.lines.iter().all(|ln| ln.end <= word || ln.end >= word + "โปรแกรม".len()), "{lines:?}");
}

/// Korean Line Break Anywhere (a paragraph attribute): off, a Korean word that does not fit moves
/// to the next line whole, with either composer and in vertical type; on, the line breaks between
/// its syllables. Each paragraph follows its own setting.
#[test]
fn korean_words_stay_whole_unless_line_break_anywhere_is_on() {
    let text = "가나다 라마바";
    let first = "가나다 ".len();
    let measure = |vertical: bool| {
        let mut t = point("가나다 라", style(20.0));
        t.vertical = vertical;
        layout(db(), &t).glyphs.iter().map(|g| g.advance).sum::<f64>()
    };
    let ends = |t: &TextObject| layout(db(), t).lines.iter().map(|l| l.end).collect::<Vec<_>>();
    for vertical in [false, true] {
        let fits = measure(vertical);
        let frame = if vertical { Rect::new(0.0, 0.0, 400.0, fits + 1.0) } else { Rect::new(0.0, 0.0, fits + 1.0, 400.0) };
        for composer in [Composer::SingleLine, Composer::EveryLine] {
            let mut t = area(text, style(20.0), frame, Justify::Left);
            (t.vertical, t.para.composer) = (vertical, composer);
            assert_eq!(ends(&t), [first, text.len()], "{composer:?} vertical {vertical}: off");
            t.para.korean_line_break_anywhere = true;
            let on = ends(&t);
            assert!(on.iter().any(|&e| e != first && e != text.len()), "{composer:?} vertical {vertical}: on {on:?}");
        }
    }
    // Per paragraph: the first breaks between syllables, the second between words.
    let fits = measure(false);
    let mut t = area(&format!("{text}\n{text}"), style(20.0), Rect::new(0.0, 0.0, fits + 1.0, 400.0), Justify::Left);
    t.para.composer = Composer::SingleLine;
    let anywhere = vectorcraft_doc::ParaStyle { korean_line_break_anywhere: true, ..t.para.clone() };
    t.set_paragraph_styles(vec![anywhere, t.para.clone()]);
    let second = text.len() + 1;
    assert_eq!(ends(&t), ["가나다 라".len(), text.len(), second + first, second + text.len()]);
}

/// Bunri-Kinshi (a paragraph attribute): on, two em dashes that do not both fit move to the next
/// line together, with either composer and in vertical type; off, or with kinsoku None, the line
/// breaks between them. Each paragraph follows its own setting.
#[test]
fn bunri_kinshi_keeps_two_em_dashes_on_one_line() {
    let text = "あいう——え";
    let (split, kept) = ("あいう—".len(), "あいう".len());
    let measure = |vertical: bool| {
        let mut t = point("あいう—", style(20.0));
        t.vertical = vertical;
        layout(db(), &t).glyphs.iter().map(|g| g.advance).sum::<f64>()
    };
    let ends = |t: &TextObject| layout(db(), t).lines.iter().map(|l| l.end).collect::<Vec<_>>();
    for vertical in [false, true] {
        let fits = measure(vertical);
        let frame = if vertical { Rect::new(0.0, 0.0, 400.0, fits + 1.0) } else { Rect::new(0.0, 0.0, fits + 1.0, 400.0) };
        for composer in [Composer::SingleLine, Composer::EveryLine] {
            let mut t = area(text, style(20.0), frame, Justify::Left);
            (t.vertical, t.para.composer) = (vertical, composer);
            assert_eq!(ends(&t), [split, text.len()], "{composer:?} vertical {vertical}: off");
            t.para.bunri_kinshi = true;
            assert_eq!(ends(&t), [kept, text.len()], "{composer:?} vertical {vertical}: on");
            t.para.kinsoku = vectorcraft_doc::Kinsoku::None;
            assert_eq!(ends(&t), [split, text.len()], "{composer:?} vertical {vertical}: kinsoku None");
        }
    }
    let fits = measure(false);
    let mut t = area(&format!("{text}\n{text}"), style(20.0), Rect::new(0.0, 0.0, fits + 1.0, 400.0), Justify::Left);
    t.para.composer = Composer::SingleLine;
    let on = vectorcraft_doc::ParaStyle { bunri_kinshi: true, ..t.para.clone() };
    t.set_paragraph_styles(vec![on, t.para.clone()]);
    let second = text.len() + 1;
    assert_eq!(ends(&t), [kept, text.len(), second + split, second + text.len()]);
}

/// Kurikaeshi Moji Shori: the character a repeat mark stands for is the last one before it that is
/// not a repeat mark, in the mark's script; ゝ and ヽ give it without voicing marks, ゞ and ヾ give
/// its voiced form when it has one.
#[test]
fn repeat_marks_stand_for_the_character_before_them() {
    use crate::shape::repeated_char;
    for (before, mark, want) in [
        ("時", '々', Some('時')),
        ("時々", '々', Some('時')),
        ("時\u{2028}", '々', Some('時')),
        ("す", 'ゝ', Some('す')),
        ("ず", 'ゝ', Some('す')),
        ("す", 'ゞ', Some('ず')),
        ("ず", 'ゞ', Some('ず')),
        ("ぱ", 'ゝ', Some('は')),
        ("は", 'ゞ', Some('ば')),
        ("ぽ", 'ゞ', Some('ぼ')),
        ("つ", 'ゞ', Some('づ')),
        ("う", 'ゞ', Some('ゔ')),
        ("あ", 'ゞ', Some('あ')),
        ("サ", 'ヽ', Some('サ')),
        ("ザ", 'ヽ', Some('サ')),
        ("サ", 'ヾ', Some('ザ')),
        ("ウ", 'ヾ', Some('ヴ')),
        ("ピ", 'ヾ', Some('ビ')),
        ("サ", 'ゝ', None),
        ("す", 'ヽ', None),
        ("す", '々', None),
        ("時", 'ゝ', None),
        ("A", '々', None),
        ("", '々', None),
        ("々ゝ", '々', None),
        ("時", 'x', None),
        // A kana followed by a combining voicing mark is that kana.
        ("か\u{3099}\u{2028}", 'ゝ', Some('か')),
        ("か\u{3099}", 'ゞ', Some('が')),
        ("ハ\u{309A}", 'ヽ', Some('ハ')),
    ] {
        assert_eq!(repeated_char(None, before, mark), want, "{before:?} {mark}");
    }
    // The character before a paragraph that continues from the frame before stands in when the text
    // before the mark in this frame has none.
    assert_eq!(repeated_char(Some('時'), "", '々'), Some('時'));
    assert_eq!(repeated_char(Some('時'), "\u{2028}々", '々'), Some('時'));
    assert_eq!(repeated_char(Some('時'), "日", '々'), Some('日'));
    assert_eq!(repeated_char(Some('す'), "", '々'), None);
}

/// Kurikaeshi Moji Shori (a paragraph attribute): on, a repeat mark that starts a line is drawn as
/// the character it repeats, in point and area type, horizontal and vertical, at a soft return or
/// where a line wraps; a mark inside a line, one starting a paragraph and every mark with the
/// setting off keep their own glyph. The line breaks and the glyphs' bytes do not change. Uses a test
/// font that draws each character with a different Latin glyph.
#[test]
fn kurikaeshi_moji_shori_draws_the_repeated_character_at_a_line_start() {
    use crate::test_fonts::{REPEAT_MARK_FAMILY, repeat_mark_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(repeat_mark_font().expect("test font"));
    let st = CharStyle { size: 20.0, font_family: REPEAT_MARK_FAMILY.into(), font_style: "Regular".into(), ..CharStyle::default() };
    let face = db.style_face(&st).expect("face");
    let glyph = |c: char| Some(face.glyph_for(c));
    let gid_of = |l: &TextLayout, b: usize| l.glyphs.iter().find(|g| g.byte == b).map(|g| g.gid);
    let ends = |l: &TextLayout| l.lines.iter().map(|line| line.end).collect::<Vec<_>>();
    // 時 | 々す | ゞ時々ザ | ヽ, then a paragraph that starts with 々.
    let text = "時\u{2028}々す\u{2028}ゞ時々ザ\u{2028}ヽ\n々";
    let at = |s: &str| text.find(s).unwrap();
    let (first_mark, voiced, inner, katakana, para_start) = (at("々す"), at("ゞ"), at("時々ザ") + "時".len(), at("ヽ"), text.len() - "々".len());
    for vertical in [false, true] {
        let mut t = TextObject::point(Point::ZERO, text, st.clone());
        t.vertical = vertical;
        let off = layout(&db, &t);
        t.set_paragraph_styles(vec![
            vectorcraft_doc::ParaStyle { kurikaeshi_moji_shori: true, ..t.para.clone() },
            vectorcraft_doc::ParaStyle { kurikaeshi_moji_shori: true, ..t.para.clone() },
        ]);
        let on = layout(&db, &t);
        assert_eq!(ends(&on), ends(&off), "vertical {vertical}");
        let bytes = |l: &TextLayout| l.glyphs.iter().map(|g| g.byte).collect::<Vec<_>>();
        assert_eq!(bytes(&on), bytes(&off), "vertical {vertical}");
        // Off, each mark has its own glyph.
        for (b, mark) in [(first_mark, '々'), (voiced, 'ゞ'), (inner, '々'), (katakana, 'ヽ'), (para_start, '々')] {
            assert_eq!(gid_of(&off, b), glyph(mark), "vertical {vertical}: off, {mark} at {b}");
        }
        assert_eq!(gid_of(&on, first_mark), glyph('時'), "vertical {vertical}: 々 drawn as 時");
        assert_eq!(gid_of(&on, voiced), glyph('ず'), "vertical {vertical}: ゞ after す drawn as ず");
        assert_eq!(gid_of(&on, katakana), glyph('サ'), "vertical {vertical}: ヽ after ザ drawn as サ");
        assert_eq!(gid_of(&on, inner), glyph('々'), "vertical {vertical}: a mark inside a line keeps its glyph");
        assert_eq!(gid_of(&on, para_start), glyph('々'), "vertical {vertical}: a paragraph's first mark keeps its glyph");
        assert!(off.repeat_marks.is_empty());
        assert_eq!(on.repeat_marks, [(first_mark, '時'), (voiced, 'ず'), (katakana, 'サ')], "vertical {vertical}");
    }
    // Where area type wraps: each line holds one character, so 々 starts the second line.
    let mut t = TextObject::point(Point::ZERO, "時々", st.clone());
    let both: f64 = layout(&db, &t).glyphs.iter().map(|g| g.advance).sum();
    t.xf = Affine::IDENTITY;
    // The Soft set lets 々 start a line.
    t.para.kinsoku = vectorcraft_doc::Kinsoku::Soft;
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, both - 1.0, 200.0).to_path(0.1)) };
    let off = layout(&db, &t);
    assert_eq!(ends(&off), ["時".len(), "時々".len()]);
    t.para.kurikaeshi_moji_shori = true;
    let on = layout(&db, &t);
    assert_eq!(ends(&on), ends(&off));
    assert_eq!(gid_of(&off, "時".len()), glyph('々'));
    assert_eq!(gid_of(&on, "時".len()), glyph('時'), "a wrapped line's 々 is drawn as 時");
    // A threaded frame whose first paragraph continues: a mark that starts the frame is drawn as the
    // character before it in the frame before, only while the paragraph continues.
    let mut t = TextObject::point(Point::ZERO, "々す\n々", st.clone());
    t.para.kurikaeshi_moji_shori = true;
    t.first_para_lead = Some('時');
    assert_eq!(gid_of(&layout(&db, &t), 0), glyph('々'), "a frame that does not continue");
    t.first_para_continues = true;
    let on = layout(&db, &t);
    assert_eq!(gid_of(&on, 0), glyph('時'), "the frame's first 々 is drawn as 時");
    assert_eq!(gid_of(&on, "々す\n".len()), glyph('々'), "the next paragraph's first mark keeps its glyph");
    assert_eq!(on.repeat_marks, [(0, '時')]);
    // Type on a path is one line: a threaded frame on a path starts it the same way.
    let mut line = BezPath::new();
    line.move_to((0.0, 50.0));
    line.line_to((500.0, 50.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let on = layout(&db, &t);
    assert!(on.on_path);
    assert_eq!(gid_of(&on, 0), glyph('時'), "type on a path: the frame's first 々 is drawn as 時");
    assert_eq!(gid_of(&on, "々す\n".len()), glyph('々'), "type on a path: the next paragraph's first mark keeps its glyph");
    assert_eq!(on.repeat_marks, [(0, '時')]);
    t.para.kurikaeshi_moji_shori = false;
    let off = layout(&db, &t);
    assert_eq!(gid_of(&off, 0), glyph('々'), "type on a path with the setting off");
    assert!(off.repeat_marks.is_empty());
    t.para.kurikaeshi_moji_shori = true;
    t.first_para_continues = false;
    assert_eq!(gid_of(&layout(&db, &t), 0), glyph('々'), "type on a path in a frame that does not continue");
}

/// Kurikaeshi Moji Shori: ゝ or ヽ typed with a combining voicing mark (U+3099) after it, which the
/// font draws as one glyph, is drawn as the voiced character at a line start, as ゞ and ヾ are.
#[test]
fn kurikaeshi_moji_shori_draws_a_decomposed_voiced_mark_voiced() {
    use crate::test_fonts::{REPEAT_MARK_FAMILY, repeat_mark_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(repeat_mark_font().expect("test font"));
    let st = CharStyle { size: 20.0, font_family: REPEAT_MARK_FAMILY.into(), font_style: "Regular".into(), ..CharStyle::default() };
    let face = db.style_face(&st).expect("face");
    let glyph = |c: char| Some(face.glyph_for(c));
    let gid_of = |l: &TextLayout, b: usize| l.glyphs.iter().find(|g| g.byte == b).map(|g| g.gid);
    for (text, mark, want) in [("す\u{2028}ゝ\u{3099}", 'ゞ', 'ず'), ("サ\u{2028}ヽ\u{3099}", 'ヾ', 'ザ')] {
        let at = text.find(['ゝ', 'ヽ']).expect("mark");
        let mut t = TextObject::point(Point::ZERO, text, st.clone());
        let off = layout(&db, &t);
        assert_eq!(gid_of(&off, at), glyph(mark), "{text:?}: off, the font draws the voiced mark");
        t.para.kurikaeshi_moji_shori = true;
        let on = layout(&db, &t);
        assert_eq!(gid_of(&on, at), glyph(want), "{text:?}");
        assert_eq!(on.repeat_marks, [(at, want)], "{text:?}");
    }
}

/// Kurikaeshi Moji Shori: a paragraph with a repeat mark at the start of each of many lines is laid
/// out in one scan of its text, not one scan of everything before each line.
#[test]
fn kurikaeshi_moji_shori_scans_a_paragraph_once() {
    use crate::shape::repeat_scanned;
    use crate::test_fonts::{REPEAT_MARK_FAMILY, repeat_mark_font};
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(repeat_mark_font().expect("test font"));
    let st = CharStyle { size: 20.0, font_family: REPEAT_MARK_FAMILY.into(), font_style: "Regular".into(), ..CharStyle::default() };
    let face = db.style_face(&st).expect("face");
    let text = format!("時{}", "\u{2028}々".repeat(2000));
    let mut t = TextObject::point(Point::ZERO, &text, st);
    t.para.kurikaeshi_moji_shori = true;
    let before = repeat_scanned();
    let l = layout(&db, &t);
    let scanned = repeat_scanned() - before;
    assert!(scanned <= 2 * text.len(), "{scanned} bytes scanned for a paragraph of {}", text.len());
    // Every line's 々 is still drawn as 時.
    assert_eq!(l.repeat_marks.len(), 2000);
    assert!(l.glyphs.iter().filter(|g| g.byte > 0 && text.get(g.byte..).is_some_and(|s| s.starts_with('々'))).all(|g| g.gid == face.glyph_for('時')));
}

/// Kurikaeshi Moji Shori: area type in a frame that isn't a rectangle, centered vertically, flows
/// again until it settles, and keeps one record for each repeat mark it draws as another character.
#[test]
fn vertically_centered_repeat_marks_in_a_round_frame_are_recorded_once() {
    use crate::test_fonts::{REPEAT_MARK_FAMILY, repeat_mark_font};
    use vectorcraft_doc::VerticalAlign;
    let db = FontDb::with_font_dirs(vec![]);
    db.add_font(repeat_mark_font().expect("test font"));
    let st = CharStyle { size: 20.0, font_family: REPEAT_MARK_FAMILY.into(), font_style: "Regular".into(), ..CharStyle::default() };
    let text = format!("時{}", "\u{2028}々".repeat(5));
    let frame = kurbo::Ellipse::new((150.0, 150.0), (150.0, 150.0), 0.0).to_path(0.1);
    let mut t = area(&text, st, Rect::new(0.0, 0.0, 300.0, 300.0), Justify::Left);
    t.kind = TextKind::Area { frame: PathData::from_bezpath(&frame) };
    t.para.kurikaeshi_moji_shori = true;
    let top = layout(&db, &t);
    let marks: Vec<(usize, char)> = text.match_indices('々').map(|(b, _)| (b, '時')).collect();
    assert_eq!(top.repeat_marks, marks);
    t.area.vertical_align = VerticalAlign::Center;
    let lay = layout(&db, &t);
    assert!(lay.lines[0].baseline > top.lines[0].baseline + 1.0, "the text moves down");
    assert_eq!(lay.repeat_marks, marks);
}

/// Bunri-Kinshi: a justified line spreads its room over the gaps between its CJK characters but not
/// over the gap inside a vertical kana repeat mark, and still fills its width.
#[test]
fn bunri_kinshi_adds_no_justification_space_inside_a_pair() {
    let text = "あ〳〵いう";
    let upper = "あ".len();
    let natural = layout(db(), &point(text, style(20.0))).glyphs.iter().find(|g| g.byte == upper).map(|g| g.advance).unwrap();
    let frame = Rect::new(0.0, 0.0, 300.0, 400.0);
    let set = |bunri: bool| {
        let mut t = area(text, style(20.0), frame, Justify::JustifyAll);
        t.para.bunri_kinshi = bunri;
        let l = layout(db(), &t);
        assert!((l.lines[0].x1 - frame.x1).abs() < 1e-6, "{bunri}: {:?}", l.lines[0]);
        l.glyphs.iter().find(|g| g.byte == upper).map(|g| g.advance).unwrap()
    };
    assert!(set(false) > natural + 1.0, "off: the gap after 〳 widens");
    assert!((set(true) - natural).abs() < 1e-6, "on: the pair keeps its spacing");
    // Nor does a Maximum Letter Spacing widen the gap between two em dashes on a line with spaces.
    let text = "ab——cd ef";
    let dash = "ab".len();
    let natural = layout(db(), &point(text, style(20.0))).glyphs.iter().find(|g| g.byte == dash).map(|g| g.advance).unwrap();
    let set = |bunri: bool| {
        let mut t = area(text, style(20.0), frame, Justify::JustifyAll);
        t.para.justification.letter_spacing = [0.0, 0.0, 100.0];
        t.para.bunri_kinshi = bunri;
        let l = layout(db(), &t);
        l.glyphs.iter().find(|g| g.byte == dash).map(|g| g.advance).unwrap()
    };
    assert!(set(false) > natural + 1.0, "off: letter spacing widens the gap after the first dash");
    assert!((set(true) - natural).abs() < 1e-6, "on: the dashes keep their spacing");
    // A Desired Letter Spacing adds no space inside the pair on a ragged line either.
    let desired = |bunri: bool| {
        let mut t = area(text, style(20.0), frame, Justify::Left);
        t.para.justification.letter_spacing = [0.0, 50.0, 100.0];
        t.para.bunri_kinshi = bunri;
        let l = layout(db(), &t);
        let adv = |b: usize| l.glyphs.iter().find(|g| g.byte == b).map(|g| g.advance).unwrap();
        (adv(dash), adv(0))
    };
    let (off, _) = desired(false);
    assert!(off > natural + 1.0, "off: Desired spacing widens the gap after the first dash");
    let (on, a) = desired(true);
    assert!((on - natural).abs() < 1e-6, "on: the dashes keep their spacing");
    assert!(a > layout(db(), &point(text, style(20.0))).glyphs[0].advance + 1.0, "on: other letters still take Desired spacing");
    // Single Word Justification's Full Justify, right to left: the second dash's cluster (the dash
    // and a combining mark) is drawn before the first dash, and the mark's gap, which opens next
    // to the first dash, takes no space. The other gaps of the word still do.
    let text = "אב——\u{301}גד";
    let (first, second) = ("אב".len(), "אב—".len());
    let width = |l: &TextLayout, b: usize| l.glyphs.iter().filter(|g| g.byte == b).map(|g| g.advance).sum::<f64>();
    let natural = layout(db(), &point(text, style(20.0)));
    assert!(natural.glyphs.iter().filter(|g| g.byte == second).count() > 1, "the dash and its mark are one cluster");
    let set = |bunri: bool| {
        let mut t = area(text, style(20.0), frame, Justify::JustifyAll);
        t.para.bunri_kinshi = bunri;
        let l = layout(db(), &t);
        assert!((l.lines[0].x1 - frame.x1).abs() < 1e-6, "{bunri}: {:?}", l.lines[0]);
        (width(&l, first), width(&l, second))
    };
    let (_, off) = set(false);
    assert!(off > width(&natural, second) + 1.0, "off: Full Justify widens the gap between the dashes");
    let (dash, on) = set(true);
    assert!((on - width(&natural, second)).abs() < 1e-6, "on: the pair keeps its spacing right to left");
    assert!(dash > width(&natural, first) + 1.0, "on: the gap on the pair's other side still widens");
}

/// No Break (Character panel menu) keeps the marked words on one line, where the same text wraps
/// at the space without the mark.
#[test]
fn no_break_keeps_marked_words_on_one_line() {
    let plain = style(20.0);
    let marked = CharStyle { no_break: true, ..plain.clone() };
    let hello: f64 = layout(db(), &point("hello ", plain.clone())).glyphs.iter().map(|g| g.advance).sum();
    let whole: f64 = layout(db(), &point("hello world", plain.clone())).glyphs.iter().map(|g| g.advance).sum();
    assert!(whole > hello + 1.0, "the second word takes room");
    let frame = Rect::new(0.0, 0.0, hello + 1.0, 200.0);
    let wrapped = layout(db(), &area("hello world", plain, frame, Justify::Left));
    assert!(wrapped.lines.len() > 1, "it wraps at the space");
    let kept = layout(db(), &area("hello world", marked, frame, Justify::Left));
    assert_eq!(kept.lines.len(), 1, "the marked words stay together");
    assert_eq!(kept.lines[0].end, "hello world".len());
}

/// Font aliases keep version and variation settings; changing fonts clears them and any glyph choice.
#[test]
fn inserted_font_preserves_settings_only_for_the_same_face() {
    use crate::test_fonts::{VARIABLE_FAMILY, variable_font};
    let db = FontDb::global();
    db.add_font(variable_font().expect("the test font builds"));
    let original = CharStyle {
        font_family: VARIABLE_FAMILY.into(),
        font_style: "Regular".into(),
        font_version: Some("Version 1".into()),
        font_axes: [("wght".into(), 650.0)].into(),
        glyph_alternate: Some(vectorcraft_doc::GlyphChoice { ch: 'a', gid: 1, font: "VaritestSans-Regular".into(), version: "Version 1".into() }),
        size: 27.0,
        tracking: 45.0,
        ..Default::default()
    };
    let mut same = original.clone();
    same.glyph_alternate = None;
    for family in [VARIABLE_FAMILY.to_uppercase(), "VaritestSans-Regular".into()] {
        assert_eq!(edit::with_insert_font(original.clone(), family, "Regular".into()), same);
    }
    let composite = "Insertion Composite 11735";
    db.set_composite_font(&vectorcraft_doc::CompositeFont::new(composite, VARIABLE_FAMILY, "Regular"));
    for (source, family) in [
        (original.clone(), FALLBACK_FAMILY),
        (CharStyle { font_family: FALLBACK_FAMILY.into(), ..original.clone() }, "Unavailable Insertion Font 11735"),
        (CharStyle { font_family: composite.into(), ..original.clone() }, VARIABLE_FAMILY),
    ] {
        let expected =
            CharStyle { font_family: family.into(), font_version: None, font_axes: Default::default(), glyph_alternate: None, ..source.clone() };
        assert_eq!(edit::with_insert_font(source, family.into(), "Regular".into()), expected);
    }
    db.remove_composite_font(composite);
}

/// Layout supplies the freshly measured glyph ink and measures the decoration bars once.
#[test]
fn layout_and_ink_reuses_the_glyph_measurement_and_includes_bars() {
    let text = point("H  ", CharStyle { underline: true, ..style(40.0) });
    let (outlines_before, bars_before) = crate::test_fonts::ink_work_on_this_thread();
    let (mut laid, ink) = layout_and_ink(db(), &text);
    let (outlines_after, bars_after) = crate::test_fonts::ink_work_on_this_thread();
    assert_eq!(outlines_after - outlines_before, 1, "the H outline is measured once");
    assert_eq!(bars_after - bars_before, 1, "the underline is measured once");
    let glyph = laid.ink_bounds().unwrap();
    let bars = decorations(&laid, db(), &text);
    assert_eq!(bars.len(), 1);
    assert_eq!(ink, Some(glyph.union(bars[0].1.bounding_box())));
    assert!(ink.unwrap().x1 > glyph.x1, "the underline reaches the trailing spaces");

    let dx = Vec2::new(17.0, 0.0);
    laid.glyphs[0].outline.apply_affine(Affine::translate(dx));
    assert_eq!(laid.ink_bounds(), Some(Affine::translate(dx).transform_rect_bbox(glyph)), "a live ink query measures the new geometry");

    let mut spaces = point("  ", CharStyle { strikethrough: true, ..style(40.0) });
    let (laid, ink) = layout_and_ink(db(), &spaces);
    assert_eq!(laid.ink_bounds(), None);
    assert!(ink.is_some_and(|b| b.width() > 0.0 && b.height() > 0.0));
    spaces.runs[0].style.strikethrough = false;
    assert_eq!(layout_and_ink(db(), &spaces).1, None);
}

/// The ink is boxed by line in area type and by neighboring letters on a path, and the boxes cover
/// what `ink_bounds` measures.
#[test]
fn ink_boxes_follow_the_lines_and_the_path() {
    let union = |boxes: &[Rect]| boxes.iter().copied().reduce(|a, b| a.union(b));
    let laid = layout(db(), &area("H\n\nHH HH", style(20.0), Rect::new(0.0, 0.0, 300.0, 200.0), Justify::Left));
    let boxes = laid.ink_boxes(|_| 0.0);
    let [short, long] = boxes[..] else { panic!("one box for each line with letters: {boxes:?}") };
    assert!(short.x1 < long.x1 && short.y1 < long.y0, "{boxes:?}");
    assert_eq!(union(&boxes), laid.ink_bounds());

    // The paint of a run grows the boxes of its own letters alone.
    let mut two_runs = area("H\n", style(20.0), Rect::new(0.0, 0.0, 300.0, 200.0), Justify::Left);
    two_runs.runs.push(TextRun::new("HH", style(20.0)));
    let laid = layout(db(), &two_runs);
    let (plain, painted) = (laid.ink_boxes(|_| 0.0), laid.ink_boxes(|run| if run == 1 { 5.0 } else { 0.0 }));
    assert_eq!(painted, [plain[0], plain[1].inflate(5.0, 5.0)]);

    let circle = PathData::from_bezpath(&kurbo::Circle::new((0.0, 0.0), 100.0).to_path(0.1));
    for (text, count) in [("H", 1), ("HHHHHHHH", 7), ("  ", 0)] {
        let mut t = point(text, style(20.0));
        t.kind = TextKind::OnPath { path: circle.clone(), start: 0.0, end: None };
        let laid = layout(db(), &t);
        let boxes = laid.ink_boxes(|_| 0.0);
        assert_eq!(boxes.len(), count, "{text:?}");
        assert_eq!(union(&boxes), laid.ink_bounds(), "{text:?}");
    }
}

#[test]
fn layout_and_ink_returns_the_ink_of_the_fitted_layout() {
    let mut t = area(&LOREM.repeat(4), style(30.0), Rect::new(0.0, 0.0, 150.0, 200.0), Justify::Left);
    t.area.fit = AreaFit::ShrinkText { min_percent: 20.0 };
    let (laid, ink) = layout_and_ink(db(), &t);
    assert!(laid.fit_scale < 1.0 && !laid.overflow, "the story has shrunk to fit");
    assert!(ink.is_some(), "the fitted story draws ink");
    assert_eq!(ink, laid.ink_bounds());
}

/// A frame whose top edge slopes a little (a rectangle turned a fraction of a degree) sets its
/// first line as near its top as a level frame does, not a whole leading lower, and holds as many
/// lines.
#[test]
fn a_frame_turned_a_little_keeps_its_first_line_at_its_top() {
    let text = |frame: Rect| {
        let mut t = area("First line\nSecond line\nThird line", style(10.0), frame, Justify::Left);
        for r in &mut t.runs {
            r.style.leading = Some(12.0);
        }
        t
    };
    // A frame the three lines just fill: a line lower, the last one no longer fits.
    let roomy = layout(db(), &text(Rect::new(10.0, 10.0, 210.0, 110.0)));
    let last = roomy.lines.last().map_or(0.0, |l| l.baseline + l.descent);
    let frame = Rect::new(10.0, 10.0, 210.0, last + 1.0);
    let level = text(frame);
    assert!(!layout(db(), &level).overflow && layout(db(), &text(Rect::new(10.0, 10.0, 210.0, last - 1.0))).overflow);
    let mut turned = level.clone();
    let turn = Affine::rotate_about(0.0015, frame.center());
    turned.kind = TextKind::Area { frame: PathData::from_bezpath(&(turn * frame.to_path(0.1))) };
    let (a, b) = (layout(db(), &level), layout(db(), &turned));
    let (first_a, first_b) = (a.lines[0].baseline, b.lines[0].baseline);
    assert!((first_b - first_a).abs() < 1.0, "the turned frame's first line moves {}", first_b - first_a);
    assert_eq!((a.lines.len(), a.overflow), (b.lines.len(), b.overflow));
}
