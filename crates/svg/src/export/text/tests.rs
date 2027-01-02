//! The advances a reader gives live type ([`reader_advances`]): the same as when the type is laid
//! out again each time, which happens only when a reader sets the type differently from its layout.
//! The type writers draw one layout of the type ([`handed`]) and write what laying it out in each
//! writer writes.

use super::*;
use craft_geom::{Point, shapes};
use vectorcraft_doc::text::{Bullet, ParaList};
use vectorcraft_doc::{Appearance, Document, JustificationOptions, Mojikumi, TextRun};

#[test]
fn a_shear_keeps_document_coordinate_precision() {
    let shear = Affine::new([7.0, 0.0, 7.0, 1.0, 0.0, 0.0]);
    let scale = stroke_scale(shear).unwrap();
    assert_eq!(scale.extra_decimals, 2, "both coordinate rounding errors can add horizontally");
}

/// The advances with `t` laid out again as a reader sets it, whatever it holds.
fn laid_out_again(t: &TextObject, lay: &vectorcraft_text::TextLayout, kerning: bool) -> HashMap<usize, (f64, f64)> {
    let mut set = TextObject { kind: TextKind::Point, ..t.clone() };
    for p in std::iter::once(&mut set.para).chain(set.paras.iter_mut()) {
        p.mojikumi = Mojikumi::None;
        p.mojikumi_before_roman = None;
        p.mojikumi_after_roman = None;
        p.justification = JustificationOptions::default();
    }
    if !kerning {
        for r in &mut set.runs {
            r.style.kerning.get_or_insert(0.0);
        }
    }
    let mut out: HashMap<usize, (f64, f64)> = HashMap::new();
    for g in vectorcraft_text::layout(FontDb::global(), &set).glyphs.iter().filter(|g| g.len > 0) {
        let (advance, _) = out.entry(g.byte).or_insert((0.0, (g.xf.translation().x - g.origin.x) * lay.fit_scale));
        *advance += g.advance * lay.fit_scale;
    }
    out
}

fn style() -> CharStyle {
    CharStyle { size: 12.0, fill: Paint::solid(vectorcraft_color::Color::BLACK), ..CharStyle::default() }
}

/// Point type with Line-end Punctuation Half Width, the setting new type gets.
fn point(text: &str) -> TextObject {
    let mut t = TextObject::point(Point::new(20.0, 20.0), text, style());
    t.para.mojikumi = Mojikumi::LineEndHalf;
    t
}

/// How many times [`reader_advances`] laid out `t` again (`kerning` as it is given), after checking
/// that it gives what laying out again gives.
fn layouts_again(t: &TextObject, kerning: bool) -> usize {
    let lay = vectorcraft_text::layout(FontDb::global(), t);
    READER_LAYOUTS.with(|n| n.set(0));
    let got = reader_advances(t, &lay, kerning);
    let again = READER_LAYOUTS.with(std::cell::Cell::get);
    assert_eq!(got, laid_out_again(t, &lay, kerning), "{:?}", t.plain_text());
    again
}

/// SVG export of `texts`, each a type object, and how many times it laid type out again for its
/// reader advances.
fn export_layouts_again(texts: Vec<TextObject>) -> (String, usize) {
    let mut d = Document::new(300.0, 200.0);
    let l = d.layers[0].id;
    for t in texts {
        let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        d.insert(Some(l), usize::MAX, n).unwrap();
    }
    READER_LAYOUTS.with(|n| n.set(0));
    let svg = crate::export(&d, &crate::ExportOptions::default());
    (svg, READER_LAYOUTS.with(std::cell::Cell::get))
}

#[test]
fn latin_type_with_mojikumi_is_not_laid_out_again() {
    assert_eq!(layouts_again(&point("Latin words, digits 2026 and (brackets)."), true), 0);
    let (svg, again) = export_layouts_again(vec![point("Ab0"), point("Ab1"), point("Ab2")]);
    assert_eq!(again, 0, "{svg}");
    assert!(svg.contains(">Ab1</tspan>"), "{svg}");
}

#[test]
fn empty_and_one_character_type() {
    assert_eq!(layouts_again(&point(""), true), 0);
    assert_eq!(layouts_again(&point("A"), true), 0);
    assert_eq!(layouts_again(&point("A"), false), 1);
    let (svg, again) = export_layouts_again(vec![point(""), point("A")]);
    assert_eq!(again, 0, "{svg}");
}

/// An empty paragraph set right to left draws nothing: the type before it stays live text.
#[test]
fn an_empty_right_to_left_paragraph_leaves_the_type_live() {
    let mut t = point("Hello\n");
    let rtl = vectorcraft_doc::ParaStyle { direction: Some(vectorcraft_doc::ParaDirection::RightToLeft), ..t.para.clone() };
    t.set_paragraph_styles(vec![t.para.clone(), rtl]);
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    assert!(lay.lines.last().is_some_and(|line| line.rtl), "the empty line runs right to left");
    let (svg, _) = export_layouts_again(vec![t]);
    assert!(svg.contains(">Hello</tspan>"), "{svg}");
}

/// Right-to-left type on a path too short for its first character shows nothing: the export does
/// not write the characters as live text, which a reader could show.
#[test]
fn right_to_left_type_that_does_not_fit_its_path_is_not_live() {
    let mut t = on_path("שלום", style());
    let mut short = BezPath::new();
    short.move_to((20.0, 100.0));
    short.line_to((20.5, 100.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&short), start: 0.0, end: None };
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    assert!(lay.overflow && lay.glyphs.is_empty() && lay.lines.iter().any(|line| line.rtl), "no character fits the path");
    let (svg, _) = export_layouts_again(vec![t]);
    assert!(!svg.contains("<text"), "{svg}");
}

#[test]
fn japanese_type_with_mojikumi_is_laid_out_again() {
    for text in ["「かな」、漢字とLatin。", "雅", "、"] {
        assert_eq!(layouts_again(&point(text), true), 1, "{text}");
    }
    // Without Mojikumi, a reader sets it as the layout does.
    let mut none = point("「かな」、漢字とLatin。");
    none.para.mojikumi = Mojikumi::None;
    assert_eq!(layouts_again(&none, true), 0);
}

#[test]
fn live_svg_preserves_custom_mojikumi_gaps_with_the_none_preset() {
    let mut t = point("雅A楽");
    t.para.mojikumi = Mojikumi::None;
    let (plain, _) = export_layouts_again(vec![t.clone()]);
    assert!(plain.contains(">雅A楽</tspan>"), "{plain}");

    t.para.mojikumi_before_roman = Some(500);
    t.para.mojikumi_after_roman = Some(750);
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    assert_eq!(lay.glyphs.len(), 3);
    let mut plain_text = t.clone();
    plain_text.para.mojikumi_before_roman = None;
    plain_text.para.mojikumi_after_roman = None;
    let plain_lay = vectorcraft_text::layout(FontDb::global(), &plain_text);
    assert_eq!(reader_advances(&t, &lay, true), reader_advances(&plain_text, &plain_lay, true));
    assert_eq!(layouts_again(&t, true), 1);
    let (spaced, again) = export_layouts_again(vec![t]);
    assert_eq!(again, 1, "{spaced}");
    for (letter, glyph) in ["雅", "A", "楽"].into_iter().zip(&lay.glyphs) {
        let end = spaced.find(&format!(">{letter}</tspan>")).unwrap();
        let tag = &spaced[..end];
        let tag = &tag[tag.rfind("<tspan").unwrap()..];
        for (axis, expected) in [("x", glyph.origin.x), ("y", glyph.origin.y)] {
            let attr = format!("{axis}=\"");
            let value = tag.split_once(&attr).unwrap().1.split('"').next().unwrap().parse::<f64>().unwrap();
            assert!((value - expected).abs() < 0.001, "{letter} {axis}: {value} != {expected}");
        }
    }
}

/// Letters the source layout sets apart are placed one by one where the canvas draws them, with
/// Insert Aki and with Tsume. Once the source spacing is out of use, they are placed as a ligature.
#[test]
fn separate_letters_with_aki_or_tsume_are_placed_where_they_are_drawn() {
    let clusters = |t: &TextObject, lay: &vectorcraft_text::TextLayout| {
        let mut bytes: Vec<usize> = reader_advances(t, lay, true).into_keys().collect();
        bytes.sort_unstable();
        bytes
    };
    for (aki_left, tsume) in [(125.0, 0.0), (0.0, 50.0)] {
        let mut t = point("fi");
        t.runs[0].style.font_family = "Source Serif 4".into();
        let mut edited = t.clone();
        edited.keep_source_spacing(None, true);
        for t in [&mut t, &mut edited] {
            (t.runs[0].style.aki_left, t.runs[0].style.tsume) = (aki_left, tsume);
        }
        t.keep_source_spacing(None, true);

        let lay = vectorcraft_text::layout(FontDb::global(), &t);
        assert_eq!(lay.glyphs.iter().map(|g| g.byte).collect::<Vec<_>>(), [0, 1]);
        assert_eq!(clusters(&t, &lay), [0, 1], "aki {aki_left}, tsume {tsume}");
        let (svg, _) = export_layouts_again(vec![t]);
        let end = svg.find(">i</tspan>").unwrap();
        let tag = &svg[..end];
        let tag = &tag[tag.rfind("<tspan").unwrap()..];
        let x = tag.split_once("x=\"").unwrap().1.split('"').next().unwrap().parse::<f64>().unwrap();
        let drawn = lay.glyphs[1].xf.translation().x;
        assert!((x - drawn).abs() < 0.001, "aki {aki_left}, tsume {tsume}: {x} != {drawn}: {svg}");

        let joined = vectorcraft_text::layout(FontDb::global(), &edited);
        assert_eq!(joined.glyphs.len(), 1);
        assert_eq!(clusters(&edited, &joined), [0], "aki {aki_left}, tsume {tsume}");
    }
}

/// An `f` with Optical kerning before an `i` without it is drawn as a letter. Laid out as a reader
/// spaces it, the two would join, and the letter keeps its own width, not the ligature's.
#[test]
fn letters_set_apart_by_optical_kerning_keep_their_own_advances() {
    let serif = CharStyle { font_family: "Source Serif 4".into(), h_scale: 150.0, ..style() };
    let mut t = point("");
    t.runs = vec![TextRun::new("f", CharStyle { optical_kerning: true, ..serif.clone() }), TextRun::new("i", serif)];
    let lay = vectorcraft_text::layout(FontDb::global(), &t);
    assert_eq!(lay.glyphs.iter().map(|g| (g.byte, g.len)).collect::<Vec<_>>(), [(0, 1), (1, 1)]);
    let segs = text_lines(&t, &lay, false).remove(0).segs;
    assert_eq!(segs.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["f", "i"]);
    for (seg, g) in segs.iter().zip(&lay.glyphs) {
        assert!((seg.advance - g.width).abs() < 1e-6, "{}: {} for {}", seg.text, seg.advance, g.width);
    }
}

/// Each character of a list marker that two fonts draw goes to the first glyph of its font, in either order
/// of the glyphs: also a character drawn with another glyph than its usual one, or with the usual glyph of
/// another character of the marker, and one that no font has.
#[test]
fn the_characters_of_a_marker_go_to_the_fonts_that_draw_them() {
    use vectorcraft_doc::text::NumberStyle;
    const FAMILY: &str = "Marker Share Test";
    let db = FontDb::global();
    let font = vectorcraft_text::test_fonts::limited_font(FAMILY, "MarkerShareTest-Regular", "1x").unwrap();
    assert_eq!(db.add_font(font), 1);
    let mut t = TextObject::point(Point::new(20.0, 20.0), "x", CharStyle { font_family: FAMILY.into(), ..style() });
    t.para.list = Some(ParaList::numbered(NumberStyle::Arabic));
    let lay = vectorcraft_text::layout(db, &t);
    let marker = lay.markers[0].clone();
    assert_eq!((marker.glyphs.clone(), marker.tab, marker.text.as_str()), (0..3, 2, "1."));
    assert_ne!(lay.glyphs[0].font_id, lay.glyphs[1].font_id, "CONTROL: another font draws the period");
    let (one, x) = (lay.glyphs[0].gid, db.face_by_id(lay.glyphs[0].font_id).unwrap().glyph_for('x'));
    for (gid, shown, number) in [(one, "1.", "1"), (x, "1.", "1"), (0, "\u{10fffd}.", "\u{10fffd}")] {
        for swapped in [false, true] {
            let mut lay = lay.clone();
            lay.glyphs[0].gid = gid;
            let mut expected = [number, "."];
            if swapped {
                lay.glyphs.swap(0, 1);
                expected.reverse();
            }
            let expected = [(0, expected[0].to_string()), (1, expected[1].to_string())];
            let shares = embedded_fonts::marker_shares(db, &lay, &marker, shown);
            assert_eq!(shares, expected, "glyph {gid} for {shown:?}, swapped: {swapped}");
        }
    }
    let mut same_glyph = lay.clone();
    same_glyph.glyphs[0].gid = x;
    let shares = embedded_fonts::marker_shares(db, &same_glyph, &marker, "x1.");
    assert_eq!(shares, [(0, "x1".to_string()), (1, ".".to_string())]);
    // A font that draws the whole marker has all of it at its first glyph.
    let mut alone = lay.clone();
    alone.glyphs[1].font_id = alone.glyphs[0].font_id;
    assert_eq!(embedded_fonts::marker_shares(db, &alone, &marker, "1."), [(0, "1.".to_string())]);
}

/// The 32nd paragraph of a lettered list is numbered "ff.", whose letters join: with spacing that is the
/// layout's own, also when only the marker has it, the type is written as outlines. Without that
/// spacing, with fewer `<tspan>` elements, and in a list that ends at "ee.", it is live text.
#[test]
fn a_marker_with_a_ligature_and_layout_spacing_is_outlined() {
    use vectorcraft_doc::text::NumberStyle;
    let written = |paragraphs: usize, optical_kerning: bool, kerning: Option<f64>, fractional_widths: bool, fewer_tspans: bool| {
        let st = CharStyle { optical_kerning, kerning, ..style() };
        let mut t = TextObject::point(Point::new(20.0, 20.0), "x\n".repeat(paragraphs).trim_end(), st);
        t.para.list = Some(ParaList::numbered(NumberStyle::LowerLetters));
        t.fractional_widths = fractional_widths;
        let out = crate::export_full(&doc_of(t, vec![]), &crate::ExportOptions { fewer_tspans, ..Default::default() }, None);
        (out.svg.contains("<text"), out.warnings.len())
    };
    for (optical_kerning, kerning, fractional_widths, outlined) in
        [(false, None, true, false), (false, None, false, true), (true, None, true, true), (true, Some(10.0), true, true)]
    {
        let got = [31, 32].map(|paragraphs| written(paragraphs, optical_kerning, kerning, fractional_widths, false));
        assert_eq!(
            got,
            [(true, 0), (!outlined, usize::from(outlined))],
            "optical {optical_kerning}, kerning {kerning:?}, fractional widths {fractional_widths}"
        );
        assert_eq!(
            written(32, optical_kerning, kerning, fractional_widths, true),
            (true, 0),
            "fewer tspans, optical {optical_kerning}, kerning {kerning:?}, fractional widths {fractional_widths}"
        );
    }
}

/// A middle dot is a character the Mojikumi sets space: type holding only middle dots is laid out
/// again with each set that spaces them.
#[test]
fn middle_dots_with_mojikumi_are_laid_out_again() {
    for set in [Mojikumi::YakumonoHankaku, Mojikumi::GyomatsuYakumonoHankaku] {
        let mut t = point("・・");
        t.para.mojikumi = set;
        assert_eq!(layouts_again(&t, true), 1, "{set:?}");
    }
}

#[test]
fn a_japanese_run_or_paragraph_lays_the_whole_object_out_again() {
    let mut runs = point("Latin ");
    runs.runs.push(TextRun::new("漢字", style()));
    assert_eq!(layouts_again(&runs, true), 1);
    let paras = point("Latin\n漢字");
    assert_eq!(layouts_again(&paras, true), 1);
}

#[test]
fn area_and_justified_type_is_laid_out_again() {
    let mut area = point("aa bb cc dd ee ff");
    area.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 60.0, 160.0)) };
    area.para.justify = Justify::JustifyLeft;
    assert_eq!(layouts_again(&area, true), 1);
    let mut spaced = point("Latin words");
    spaced.para.justification = JustificationOptions { letter_spacing: [0.0, 5.0, 10.0], ..JustificationOptions::default() };
    assert_eq!(layouts_again(&spaced, true), 1);
}

#[test]
fn unkerned_advances_lay_out_again_only_for_runs_without_manual_kerning() {
    let mut wide = point("AVAV");
    wide.runs[0].style.h_scale = 150.0;
    assert_eq!(layouts_again(&wide, false), 1);
    wide.runs[0].style.kerning = Some(0.0);
    assert_eq!(layouts_again(&wide, false), 0);
}

#[test]
fn list_items_with_latin_markers_are_not_laid_out_again() {
    let mut bullets = point("first\nsecond");
    bullets.para.list = Some(ParaList::bulleted(Bullet::Dot));
    assert_eq!(layouts_again(&bullets, true), 0);
    let mut numbers = point("一つ\n二つ");
    numbers.para.list = Some(ParaList::numbered(vectorcraft_doc::text::NumberStyle::Arabic));
    assert_eq!(layouts_again(&numbers, true), 1);
}

#[test]
fn a_mixed_document_lays_out_again_only_the_japanese_type() {
    let (svg, again) = export_layouts_again(vec![point("Latin"), point("「かな」。"), point(""), point("Ab2")]);
    assert_eq!(again, 1, "{svg}");
}

/// Type `t`, with the object's own fills and strokes `items`, alone in a document.
fn doc_of(t: TextObject, items: Vec<AppearanceItem>) -> Document {
    let mut d = Document::new(300.0, 200.0);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.appearance.items = items;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

/// Type on a straight path across the page.
fn on_path(text: &str, st: CharStyle) -> TextObject {
    let mut t = TextObject::point(Point::ZERO, text, st);
    let mut line = BezPath::new();
    line.move_to((20.0, 100.0));
    line.line_to((280.0, 100.0));
    t.kind = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    t
}

/// A character style with a stroke on side `align`.
fn stroked(align: StrokeAlign) -> CharStyle {
    CharStyle { stroke: Paint::solid(vectorcraft_color::Color::rgb8(200, 0, 0)), stroke_width: 2.0, stroke_align: align, ..style() }
}

fn red_fill() -> Vec<AppearanceItem> {
    vec![AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0))))]
}

/// The type the writers handle differently, each with how many times its export lays the type
/// out: once, plus the layout of the copy that checks for hanging glyphs on a path; and how many
/// times with each writer laying the type out on its own ([`LAY_OUT_AGAIN`]).
fn writer_cases() -> Vec<(&'static str, Document, crate::ExportOptions, u64, u64)> {
    let opts = crate::ExportOptions::default;
    let outlined = || crate::ExportOptions { outline_text: true, ..crate::ExportOptions::default() };
    let mut runs = point("Red ");
    runs.runs.push(TextRun::new("green ", CharStyle { underline: true, ..stroked(StrokeAlign::Outside) }));
    runs.runs.push(TextRun::new("blue", CharStyle { strikethrough: true, ..style() }));
    let mut many = point("");
    many.runs = (0..200).map(|i| TextRun::new(if i % 7 == 6 { " " } else { "x" }, CharStyle { size: 8.0 + f64::from(i % 5), ..style() })).collect();
    let mut rtl_run = point("abc");
    rtl_run.runs[0].style.char_direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
    let mut skewed = on_path("Skewed", style());
    skewed.path_effect = vectorcraft_doc::PathEffect::Skew;
    let mut hanging = on_path("\u{201C}Quoted.\u{201D}", style());
    hanging.optical_margin = true;
    let mut inside = point("Inside out");
    inside.runs.push(TextRun::new(" plain", style()));
    inside.runs[0].style = CharStyle { underline: true, ..stroked(StrokeAlign::Inside) };
    let outside = TextObject::point(Point::new(20.0, 20.0), "Outside", stroked(StrokeAlign::Outside));
    let mut unpainted = point("Filled type");
    unpainted.runs[0].style.fill = Paint::None;
    vec![
        ("unpainted point type with a fill", doc_of(unpainted, red_fill()), opts(), 1, 1),
        ("point type", doc_of(point("Plain type"), vec![]), opts(), 1, 1),
        ("point type with a fill", doc_of(point("Filled type"), red_fill()), opts(), 1, 2),
        ("type on a path", doc_of(on_path("Type on a path", style()), vec![]), opts(), 1, 2),
        ("type on a path with a fill", doc_of(on_path("Filled path type", style()), red_fill()), opts(), 1, 3),
        ("bidirectional type", doc_of(point("abc \u{5D0}\u{5D1}\u{5D2} def"), vec![]), opts(), 1, 1),
        ("a run set right to left", doc_of(rtl_run, vec![]), opts(), 1, 1),
        ("bidirectional type on a path", doc_of(on_path("abc \u{5D0}\u{5D1}\u{5D2}", style()), vec![]), opts(), 1, 2),
        ("type on a path with Skew", doc_of(skewed, vec![]), opts(), 1, 2),
        ("type on a path that may hang", doc_of(hanging, vec![]), opts(), 2, 3),
        ("outside character stroke", doc_of(outside, vec![]), opts(), 1, 3),
        ("inside character stroke", doc_of(inside, vec![]), opts(), 1, 3),
        ("runs with a stroke and decorations", doc_of(runs.clone(), vec![]), opts(), 1, 3),
        ("runs as outlines", doc_of(runs.clone(), vec![]), outlined(), 1, 1),
        ("outside stroke on a path with a fill", doc_of(on_path("Stroked", stroked(StrokeAlign::Outside)), red_fill()), opts(), 1, 4),
        ("inside stroke on a path", doc_of(on_path("Stroked", stroked(StrokeAlign::Inside)), vec![]), opts(), 1, 4),
        ("many runs as outlines", doc_of(many.clone(), vec![]), outlined(), 1, 1),
        ("many runs", doc_of(many, vec![]), opts(), 1, 1),
    ]
}

/// SVG export of `d` with each type writer laying the type out again (`again`) or drawing the
/// layout it is handed, and how many times the export laid type out.
fn export_counting(d: &Document, opts: &crate::ExportOptions, again: bool) -> (crate::Output, u64) {
    LAY_OUT_AGAIN.with(|a| a.set(again));
    let before = vectorcraft_text::test_fonts::layouts_on_this_thread();
    let out = crate::export_full(d, opts, None);
    let laid = vectorcraft_text::test_fonts::layouts_on_this_thread() - before;
    LAY_OUT_AGAIN.with(|a| a.set(false));
    (out, laid)
}

#[test]
fn every_type_writer_draws_one_layout() {
    for (name, d, opts, layouts, own_layouts) in writer_cases() {
        let (out, laid) = export_counting(&d, &opts, false);
        assert_eq!(laid, layouts, "{name}: {}", out.svg);
        // The same file and warnings as each writer laying the type out on its own.
        let (again, laid_again) = export_counting(&d, &opts, true);
        assert_eq!(laid_again, own_layouts, "{name}");
        assert_eq!(out.svg, again.svg, "{name}");
        assert_eq!(out.warnings, again.warnings, "{name}");
        assert_eq!(out.setting_notes, again.setting_notes, "{name}");
    }
}

/// The CPU time this thread has run, from Linux's scheduler statistics; wall time elsewhere.
fn thread_time(start: std::time::Instant) -> std::time::Duration {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok())
        .map_or_else(|| start.elapsed(), std::time::Duration::from_nanos)
}

fn median(mut v: Vec<std::time::Duration>) -> std::time::Duration {
    v.sort();
    v[v.len() / 2]
}

/// Timing, not a check: SVG export of a large document with each writer laying the type out again
/// and with one layout handed to them, alternating, seven runs each; and grouping the glyphs of
/// type with 1,000 runs by run, one filter per run against one pass. Run with
/// `cargo test --release -p vectorcraft-svg --lib svg_type_layout_timing -- --ignored --nocapture`.
#[test]
#[ignore = "timing"]
fn svg_type_layout_timing() {
    let mut d = Document::new(2000.0, 2000.0);
    let l = d.layers[0].id;
    let add = |d: &mut Document, t: TextObject, items: Vec<AppearanceItem>| {
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.appearance.items = items;
        d.insert(Some(l), usize::MAX, n).unwrap();
    };
    let words: String = "Type set along a path for timing. ".chars().cycle().take(60).collect();
    for _ in 0..1000 {
        add(&mut d, on_path(&words, style()), vec![]);
    }
    let hebrew = "abc \u{5D0}\u{5D1}\u{5D2}\u{5D3} def ".repeat(6);
    for _ in 0..1000 {
        add(&mut d, point(&hebrew.chars().take(80).collect::<String>()), vec![]);
    }
    for _ in 0..300 {
        add(&mut d, TextObject::point(Point::new(20.0, 20.0), "Stroked outside", stroked(StrokeAlign::Outside)), vec![]);
    }
    let mut runs = point("");
    runs.runs = (0..1000).map(|i| TextRun::new(if i % 9 == 8 { " " } else { "x" }, CharStyle { size: 8.0 + f64::from(i % 3), ..style() })).collect();
    let mut outlined = Document::new(2000.0, 2000.0);
    let ol = outlined.layers[0].id;
    for _ in 0..300 {
        let n = Node::new(outlined.alloc_id(), NodeKind::Text(Box::new(runs.clone())));
        outlined.insert(Some(ol), usize::MAX, n).unwrap();
    }
    let docs = [
        ("1,000 on a path, 1,000 bidirectional, 300 outside strokes", &d, crate::ExportOptions::default()),
        ("300 texts of 1,000 runs as outlines", &outlined, crate::ExportOptions { outline_text: true, ..crate::ExportOptions::default() }),
    ];
    for (name, doc, opts) in docs {
        let (one, again) = (export_counting(doc, &opts, false), export_counting(doc, &opts, true));
        assert_eq!(one.0.svg, again.0.svg, "{name}");
        let (mut base, mut handed) = (vec![], vec![]);
        for _ in 0..7 {
            for (again, times) in [(true, &mut base), (false, &mut handed)] {
                let start = std::time::Instant::now();
                let t0 = thread_time(start);
                let _ = export_counting(doc, &opts, again);
                times.push(thread_time(start) - t0);
            }
        }
        let (from, to, base_median, handed_median) = (again.1, one.1, median(base.clone()), median(handed.clone()));
        println!(
            "{name}: layouts {from} -> {to}; laid out again {base:?} (median {base_median:?}); one layout {handed:?} (median {handed_median:?})"
        );
    }
    // The glyphs of one 1,000-run text, grouped by run 300 times.
    let lay = vectorcraft_text::layout(FontDb::global(), &runs);
    let (mut filtered, mut bucketed) = (vec![], vec![]);
    for _ in 0..7 {
        let start = std::time::Instant::now();
        let t0 = thread_time(start);
        for _ in 0..300 {
            for i in 0..runs.runs.len() {
                for g in lay.glyphs.iter().filter(|g| g.run == i) {
                    std::hint::black_box(g);
                }
            }
        }
        filtered.push(thread_time(start) - t0);
        let start = std::time::Instant::now();
        let t0 = thread_time(start);
        for _ in 0..300 {
            let mut run_glyphs = vec![Vec::new(); runs.runs.len()];
            for g in &lay.glyphs {
                if let Some(gs) = run_glyphs.get_mut(g.run) {
                    gs.push(g);
                }
            }
            for g in run_glyphs.iter().flatten() {
                std::hint::black_box(g);
            }
        }
        bucketed.push(thread_time(start) - t0);
    }
    println!(
        "grouping 300 texts of 1,000 runs: filter per run {filtered:?} (median {:?}); one pass {bucketed:?} (median {:?})",
        median(filtered.clone()),
        median(bucketed.clone())
    );
}

/// Frame anonymity cannot collide with a valid maximum document ID.
#[test]
fn review11_frame_identity_is_explicit() {
    for mode in 0..4 {
        let mut d = Document::new(200.0, 100.0);
        let mut t = point("Hi");
        t.kind = TextKind::Area { frame: shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 160.0, 80.0)) };
        if mode > 0 {
            t.type_path_paint = Some(Box::new(Appearance::default_art()));
        }
        let mut n = Node::new(NodeId(u64::MAX), NodeKind::Text(Box::new(t)));
        n.name = Some("maximum-node".into());
        if mode == 2 {
            n.appearance.set_fill(Paint::solid(vectorcraft_color::Color::BLACK));
        }
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let opts = crate::ExportOptions { outline_text: mode == 0 || mode == 3, ..Default::default() };
        let svg = crate::export(&d, &opts);
        assert_eq!(svg.matches("id=\"maximum-node\"").count(), 1, "{svg}");
    }
}

/// Type without letters that is written as outlines, with or without the object's own fill, leaves no empty
/// group in the file, and no link around it. The same type with letters keeps its group, and SVG Source keeps an element for each object.
#[test]
fn blank_type_written_as_outlines_leaves_no_empty_group() {
    use craft_svg::tree::usvg::roxmltree;
    let export = |t: TextObject, items: Vec<AppearanceItem>, editor_markers: bool| {
        let mut d = Document::new(300.0, 200.0);
        let l = d.layers[0].id;
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.name = Some("type".into());
        n.edit_attrs(|a| a.url = "https://example.com/type".into());
        n.appearance.items = items;
        d.insert(Some(l), 0, n).unwrap();
        let below = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::default_art());
        d.insert(Some(l), 1, below).unwrap();
        crate::export(&d, &crate::ExportOptions { outline_text: true, editor_markers, ..Default::default() })
    };
    let empty_groups = |svg: &str| {
        let xml = roxmltree::Document::parse(svg).unwrap();
        xml.descendants().filter(|n| n.has_tag_name("g") && !n.children().any(|c| c.is_element())).count()
    };
    for styled in [style(), stroked(StrokeAlign::Outside)] {
        for items in [vec![], red_fill()] {
            let of = |text: &str| TextObject::point(Point::new(20.0, 20.0), text, styled.clone());
            let blank = export(of("   "), items.clone(), false);
            let counts = |svg: &str| (empty_groups(svg), svg.matches("id=\"type\"").count(), svg.matches("<a ").count());
            assert_eq!(counts(&blank), (0, 0, 0), "{blank}");
            let letters = export(of("Hi"), items.clone(), false);
            assert_eq!(counts(&letters), (0, 1, 1), "{letters}");
            let source = export(of("   "), items, true);
            assert_eq!(source.matches("id=\"type\"").count(), 1, "{source}");
        }
    }
}

/// Splitting a clipping frame's identity preserves links on the character artwork.
#[test]
fn review11_clipping_text_keeps_url() {
    let mut d = Document::new(200.0, 100.0);
    let mut t = point("Hi");
    t.kind = TextKind::Area { frame: shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 160.0, 80.0)) };
    t.type_path_paint = Some(Box::new(Appearance::default_art()));
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.edit_attrs(|a| a.url = "https://example.com/frame".into());
    let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(n)]);
    group.set_clips(true);
    d.insert(Some(d.layers[0].id), 0, group).unwrap();
    let svg = crate::export(&d, &crate::ExportOptions::default());
    assert!(svg.contains("xlink:href=\"https://example.com/frame\""), "{svg}");
}

/// A clipping text background carries identity only when characters carry none.
#[test]
fn review13_background_only_clip_identity() {
    for (characters, effected) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = Document::new(200.0, 100.0);
        let mut t = point("Hi");
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 80.0)) };
        t.type_path_paint = Some(Box::new(Appearance::default_art()));
        if !characters {
            for r in &mut t.runs {
                r.style.fill = Paint::None;
            }
        }
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.name = Some("clip-text".into());
        n.edit_attrs(|a| {
            a.url = "https://example.com/clip".into();
            a.data.push(("role".into(), "clip".into()));
        });
        if effected {
            n.appearance.effects.push(vectorcraft_doc::Effect {
                id: "distort.transform".into(),
                params: serde_json::json!({"moveH": 10}),
                visible: true,
            });
        }
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(n)]);
        g.set_clips(true);
        d.insert(Some(d.layers[0].id), 0, g).unwrap();
        let svg = crate::export(&d, &crate::ExportOptions::default());
        assert_eq!(svg.matches("id=\"clip-text\"").count(), 1, "characters={characters}, effected={effected}: {svg}");
        assert!(svg.contains("xlink:href=\"https://example.com/clip\""), "{svg}");
        assert!(svg.contains("data-role=\"clip\""), "{svg}");
    }
}

/// An SVG that keeps hidden objects writes the painted frame of hidden clipping type, not displayed,
/// also when a geometry effect of the type is applied first. Other SVGs leave the frame out.
#[test]
fn an_svg_that_keeps_hidden_objects_writes_the_frame_of_hidden_clipping_type() {
    use craft_svg::tree::usvg::roxmltree;

    for effected in [false, true] {
        let mut d = Document::new(200.0, 100.0);
        let mut t = point("Hi");
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 80.0)) };
        let frame = Appearance::basic(Paint::solid(vectorcraft_color::Color::rgb8(40, 60, 200)), Paint::None, 0.0);
        t.type_path_paint = Some(Box::new(frame));
        let mut clip = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        clip.visible = false;
        if effected {
            let params = serde_json::json!({"moveH": 10});
            clip.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        }
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), Appearance::default_art());
        let mut group = Node::group(d.alloc_id(), vec![Arc::new(clip), Arc::new(square)]);
        group.set_clips(true);
        d.insert(Some(d.layers[0].id), 0, group).unwrap();

        // Whether each element with the color of the frame is displayed.
        let frames = |hidden_layers: bool| -> Vec<bool> {
            let svg = crate::export(&d, &crate::ExportOptions { hidden_layers, ..Default::default() });
            let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
            let xml = roxmltree::Document::parse_with_options(&svg, options).unwrap();
            let filled = xml.descendants().filter(|n| n.attribute("fill") == Some("#283cc8"));
            filled.map(|n| !n.ancestors().any(|a| a.attribute("display") == Some("none"))).collect()
        };
        assert_eq!(frames(true), [false], "with an effect: {effected}");
        assert_eq!(frames(false), [false; 0], "with an effect: {effected}");
    }
}

/// Each frame of a clipping story has its identity on one element, even when it paints only its background.
#[test]
fn the_frames_of_a_clipping_story_keep_one_identity_each() {
    for characters in [false, true] {
        let mut d = Document::new(200.0, 100.0);
        let looks = [
            ("filled", characters, false, false),
            ("stroked", false, characters, false),
            ("both", characters, characters, false),
            ("frame-only", false, false, false),
            ("shadowed-frame", false, false, true),
        ];
        let frames = looks.map(|(name, fill, stroke, shadow)| {
            let mut t = point("Hi");
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 80.0)) };
            t.type_path_paint = Some(Box::new(Appearance::default_art()));
            for r in &mut t.runs {
                let paint = |on: bool| if on { Paint::solid(vectorcraft_color::Color::BLACK) } else { Paint::None };
                (r.style.fill, r.style.stroke, r.style.stroke_width) = (paint(fill), paint(stroke), 1.0);
            }
            let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
            n.name = Some(name.into());
            n.edit_attrs(|a| a.data.push(("role".into(), name.into())));
            if shadow {
                n.appearance.effects.push(vectorcraft_doc::Effect {
                    id: "stylize.dropShadow".into(),
                    params: serde_json::json!({"x": 10, "y": 10, "blur": 2}),
                    visible: true,
                });
            }
            Arc::new(n)
        });
        let mut story = Node::group(d.alloc_id(), frames.to_vec());
        story.name = Some("story".into());
        story.extras_mut().clip_pieces = true;
        let mut g = Node::group(d.alloc_id(), vec![Arc::new(story)]);
        g.set_clips(true);
        d.insert(Some(d.layers[0].id), 0, g).unwrap();
        let svg = crate::export(&d, &crate::ExportOptions::default());
        assert_eq!(svg.matches("id=\"story\"").count(), 1, "{svg}");
        for (name, ..) in looks {
            assert_eq!(svg.matches(&format!("id=\"{name}\"")).count(), 1, "{name}: {svg}");
            assert_eq!(svg.matches(&format!("data-role=\"{name}\"")).count(), 1, "{name}: {svg}");
        }
    }
}

#[test]
fn a_baked_clipping_story_writes_a_painted_frames_identity_once() {
    let mut d = Document::new(200.0, 100.0);
    let mut text = point("Hi");
    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)) };
    for run in &mut text.runs {
        run.style.stroke = Paint::solid(vectorcraft_color::Color::BLACK);
        run.style.stroke_width = 1.0;
    }
    let mut painted = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text.clone())));
    painted.name = Some("Painted frame".into());
    painted.edit_attrs(|a| a.data.push(("role".into(), "painted-frame".into())));

    text.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(80.0, 0.0, 160.0, 80.0)) };
    let mut moved = Node::new(d.alloc_id(), NodeKind::Text(Box::new(text)));
    moved.appearance.effects.push(vectorcraft_doc::Effect {
        id: "distort.transform".into(),
        params: serde_json::json!({"moveH": 10}),
        visible: true,
    });
    let mut story = Node::group(d.alloc_id(), vec![Arc::new(painted), Arc::new(moved)]);
    story.extras_mut().clip_pieces = true;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(story)]);
    group.set_clips(true);
    d.insert(Some(d.layers[0].id), 0, group).unwrap();

    let svg = crate::export(&d, &crate::ExportOptions::default());
    assert_eq!(svg.matches("id=\"Painted_frame\"").count(), 1, "{svg}");
    assert!(!svg.contains("id=\"Painted_frame-2\""), "{svg}");
    assert_eq!(svg.matches("data-name=\"Painted frame\"").count(), 1, "{svg}");
    assert_eq!(svg.matches("data-role=\"painted-frame\"").count(), 1, "{svg}");
}

#[test]
fn svg_source_marks_the_fill_copy_of_a_path_clipping_with_type() {
    use craft_svg::tree::usvg::roxmltree;

    let mut doc = Document::new(200.0, 100.0);
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(point("Hi"))));
    let mut appearance = Appearance::default_art();
    appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
    appearance.stroke_mut().unwrap().blend = BlendMode::Multiply;
    let path_id = doc.alloc_id();
    let path = Node::path(path_id, shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), appearance);
    let mut pieces = Node::group(doc.alloc_id(), vec![Arc::new(text), Arc::new(path)]);
    pieces.extras_mut().clip_pieces = true;
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(pieces)]);
    group.set_clips(true);
    doc.insert(Some(doc.layers[0].id), 0, group).unwrap();

    let source = crate::source::project(&doc).source;
    let path_key = crate::source::PATH_KEY;
    assert_eq!(source.matches(path_key).count(), 1, "{source}");
    let xml = roxmltree::Document::parse(&source).unwrap();
    let marked = xml.descendants().find(|node| node.attribute(path_key) == Some("true")).unwrap();
    let owner = marked.ancestors().skip(1).find_map(|node| node.attribute("data-vc-source-node"));
    assert_eq!(owner, Some(path_id.0.to_string().as_str()), "{source}");
}

/// Separating a frame to bake its effects keeps the text object's SVG identity on one element.
#[test]
fn baked_type_frame_keeps_one_text_identity() {
    for bake in [false, true] {
        let mut d = Document::new(200.0, 100.0);
        let mut t = point("Hi");
        t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 80.0)) };
        let mut frame = Appearance::default_art();
        if bake {
            frame.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 10}), visible: true });
        }
        t.type_path_paint = Some(Box::new(frame));
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.name = Some("linked-text".into());
        n.edit_attrs(|a| {
            a.url = "https://example.com/text".into();
            a.data.push(("role".into(), "sample".into()));
        });
        d.insert(Some(d.layers[0].id), 0, n).unwrap();

        let svg = crate::export(&d, &crate::ExportOptions::default());
        assert!(svg.contains("id=\"linked-text\""), "{svg}");
        assert_eq!(svg.matches("linked-text").count(), 1, "{svg}");
        assert_eq!(svg.matches("xlink:href=\"https://example.com/text\"").count(), 1, "{svg}");
        assert_eq!(svg.matches("data-role=\"sample\"").count(), 1, "{svg}");
        assert!(svg.contains("<text"), "characters stay editable: {svg}");
    }
}

#[test]
fn svg_source_does_not_mark_synthetic_text_paths_as_editable() {
    use vectorcraft_color::Color;
    use vectorcraft_doc::FillLayer;

    let items = vec![
        AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::BLACK))),
        AppearanceItem::Fill(FillLayer::new(Paint::solid(Color::rgb8(40, 60, 200)))),
    ];
    let mut doc = doc_of(point("A"), items);
    doc.node_mut_at(&[0, 0]).unwrap().appearance.set_contents_at(2);

    let source = crate::source::project(&doc).source;
    assert_eq!(source.matches("<path ").count(), 2, "{source}");
    assert!(!source.contains(crate::source::PATH_KEY), "{source}");
}

/// The element SVG Source marks for a type object shows the object's own opacity, and the text
/// inside it that of the object's fill.
#[test]
fn svg_source_keeps_the_opacity_of_an_own_fill_off_the_object() {
    let mut t = point("A");
    t.runs[0].style.fill = Paint::None;
    let mut items = red_fill();
    if let Some(AppearanceItem::Fill(f)) = items.first_mut() {
        f.opacity = 0.5;
    }
    let mut doc = doc_of(t, items);
    doc.node_mut_at(&[0, 0]).unwrap().opacity = 0.75;

    let source = crate::source::project(&doc).source;
    let tag = |name: &str| {
        let tag = source.split(name).nth(1).unwrap_or_else(|| panic!("no {name}: {source}"));
        &tag[..tag.find('>').unwrap()]
    };
    let text = tag("<text ");
    assert!(text.contains("opacity=\"0.5\"") && text.contains("fill=\"#ff0000\"") && !text.contains("data-vc-source-node"), "{source}");
    let object = source.lines().rfind(|l| l.contains("data-vc-source-node")).unwrap();
    assert!(object.contains("<g ") && object.contains(" opacity=\"0.75\""), "{source}");
    assert!(!source.contains("<path "), "{source}");
}

/// A line end or the start of a run splits a joined word where Arabic letters stand on both sides of
/// it, marks and invisible format characters between them included, and not at a space, a line break,
/// a zero width non-joiner or in Hebrew.
#[test]
fn a_wrap_or_a_run_between_arabic_letters_splits_a_joined_word() {
    let t = TextObject::point(Point::ZERO, "\u{628}\u{628}", CharStyle::default());
    let line = vectorcraft_text::layout(FontDb::global(), &t).lines.remove(0);
    let inside = |before: &str, after: &str| {
        let plain = format!("{before}{after}");
        let splits = |end: usize, starts: &[usize]| {
            let line = vectorcraft_text::LineInfo { start: 0, end, ..line.clone() };
            splits_joined_word(&plain, &line, starts)
        };
        assert!(!splits(plain.len(), &[0]), "one run on one line: {plain:?}");
        let wraps = splits(before.len(), &[0]);
        assert_eq!(splits(plain.len(), &[0, before.len()]), wraps, "{before:?} {after:?}");
        wraps
    };
    for before in ["\u{628}", "\u{628}\u{64E}", "\u{628}\u{200B}", "\u{628}\u{200D}", "\u{628}\u{200F}"] {
        assert!(inside(before, "\u{628}"), "{before:?}");
    }
    assert!(inside("\u{628}", "\u{200D}\u{628}"));
    for (before, after) in [
        ("\u{628} ", "\u{628}"),
        ("\u{628}", "\n\u{628}"),
        ("\u{628}\u{200C}", "\u{628}"),
        ("\u{628}", "\u{200C}\u{628}"),
        ("\u{628}-", "\u{628}"),
        ("\u{628}", "abc"),
        ("\u{628}", ""),
        ("\u{5D0}", "\u{5D0}"),
    ] {
        assert!(!inside(before, after), "{before:?} {after:?}");
    }
}

/// Whether the fonts embedded for `t`, laid out as `lay`, draw it as bidirectional type, in a file that may
/// hold them whole.
fn drawn_alike(t: &TextObject, lay: &vectorcraft_text::TextLayout) -> bool {
    embedded_fonts_draw_bidi(t, lay, &FontsWithLayout::of(t, lay, |_| false, |_| false))
}

/// An embedded subset draws right-to-left characters that are set as their own glyphs at their own
/// widths, and not kerned, moved or replaced ones.
#[test]
fn embedded_fonts_draw_only_plain_right_to_left_glyphs() {
    use vectorcraft_text::test_fonts::{RIGHT_TO_LEFT_OPTICAL_FAMILY, right_to_left_optical_font};
    let db = FontDb::global();
    db.add_font(right_to_left_optical_font().unwrap());
    let style = CharStyle { font_family: RIGHT_TO_LEFT_OPTICAL_FAMILY.into(), ..CharStyle::default() };
    let t = TextObject::point(Point::new(20.0, 20.0), "\u{5D0}\u{5D1}", style);
    let lay = vectorcraft_text::layout(db, &t);
    assert!(lay.glyphs.len() == 2 && lay.glyphs.iter().all(|g| g.rtl));
    assert!(drawn_alike(&t, &lay));
    for (name, advance, placement, gid) in [("kerned", -0.5, 0.0, 0), ("placed", 0.0, 0.5, 0), ("replaced", 0.0, 0.0, 1)] {
        let mut lay = lay.clone();
        let g = &mut lay.glyphs[0];
        g.advance += advance;
        g.width_start += placement;
        g.gid += gid;
        assert!(!drawn_alike(&t, &lay), "{name}");
    }
    // A mark that the font moves up or down alone: its advance and its place along the line stay.
    let mut raised = lay.clone();
    raised.glyphs[0].pivot.y += 100.0;
    assert!(!drawn_alike(&t, &raised), "raised");
    // A character the font has no glyph for (gimel), drawn as the font's glyph 0.
    let mut other = t.clone();
    other.runs[0].text = "\u{5D0}\u{5D2}".into();
    let mut missing = lay.clone();
    missing.glyphs.iter_mut().find(|g| g.byte == 2).unwrap().gid = 0;
    assert!(!drawn_alike(&other, &missing), "missing");
}

/// An embedded subset doesn't draw left-to-right characters the font kerns, whose other width would
/// move the right-to-left characters and the other runs of their line. Tracking and manual kerning are
/// written as `letter-spacing`, and All Caps as capitals, so a subset draws them. Characters without ink
/// or room and left-to-right lines of one run are not checked.
#[test]
fn embedded_fonts_draw_only_unkerned_left_to_right_glyphs() {
    use vectorcraft_text::test_fonts::{PAIR_KERNING_FAMILY, RIGHT_TO_LEFT_OPTICAL_FAMILY, pair_kerning_font, right_to_left_optical_font};
    let db = FontDb::global();
    db.add_font(pair_kerning_font().unwrap());
    db.add_font(right_to_left_optical_font().unwrap());
    // `text` in a right-to-left paragraph, before a full stop, which is drawn right to left.
    let drawn = |text: &str, edit: fn(&mut CharStyle)| {
        let plain = CharStyle { font_family: PAIR_KERNING_FAMILY.into(), ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(20.0, 20.0), text, plain.clone());
        t.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
        edit(&mut t.runs[0].style);
        t.runs.push(TextRun::new(".", plain));
        let lay = vectorcraft_text::layout(db, &t);
        assert!(lay.glyphs.iter().any(|g| g.rtl), "{text}");
        drawn_alike(&t, &lay)
    };
    // The font kerns A followed by V and no other of these pairs.
    assert!(!drawn("AV", |_| {}));
    assert!(drawn("VA", |_| {}));
    assert!(drawn("va", |st| st.all_caps = true));
    assert!(drawn("VA", |st| st.tracking = 100.0));
    // Manual kerning takes the place of the font's.
    assert!(drawn("AV", |st| st.kerning = Some(50.0)));
    // One character that All Caps shows as two, F and I.
    assert!(drawn("\u{FB01}", |st| st.all_caps = true));
    // A direction mark and a soft return.
    assert!(drawn("VA\u{200E}", |_| {}));
    assert!(drawn("\u{2028}VA", |_| {}));
    // The kerned pair is on a line of its own.
    assert!(drawn("AV\nVA", |_| {}));
    // Also where that line wraps at a space drawn right to left, which isn't written.
    let style = CharStyle { font_family: PAIR_KERNING_FAMILY.into(), ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(20.0, 20.0), "AV ", style.clone());
    let hebrew = CharStyle { font_family: RIGHT_TO_LEFT_OPTICAL_FAMILY.into(), ..CharStyle::default() };
    t.runs.push(TextRun::new("\u{5D0}\u{5D1}", hebrew));
    t.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
    let advance: f64 = vectorcraft_text::layout(db, &t).glyphs.iter().map(|g| g.advance).sum();
    t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, advance * 0.75, 100.0)) };
    let lay = vectorcraft_text::layout(db, &t);
    assert!(lay.lines.len() == 2 && lay.glyphs.iter().any(|g| g.line == 0 && g.rtl), "{:?}", lay.lines);
    assert!(drawn_alike(&t, &lay));
    // A run after the kerned pair on its line has no position of its own: the pair moves it.
    for (pair, live) in [("AV", false), ("VA", true)] {
        let mut t = TextObject::point(Point::new(20.0, 20.0), pair, style.clone());
        t.runs.push(TextRun::new("i\nVA.", CharStyle { size: style.size * 2.0, ..style.clone() }));
        t.para.direction = Some(vectorcraft_doc::ParaDirection::RightToLeft);
        let lay = vectorcraft_text::layout(db, &t);
        // Only the full stop on the second line is drawn right to left.
        assert!(lay.glyphs.iter().any(|g| g.rtl) && lay.glyphs.iter().filter(|g| g.byte < 3).all(|g| !g.rtl), "{pair}");
        assert_eq!(drawn_alike(&t, &lay), live, "{pair}");
    }
}

/// A font that the file holds whole for the marks of one run draws every run that names it with its layout
/// features, a kerned pair beside right-to-left type included. It doesn't where the file may not hold it
/// whole, nor a character that the font has no glyph for. A tab needs no glyph.
#[test]
fn a_font_embedded_whole_draws_every_run_that_names_it() {
    use vectorcraft_text::test_fonts::{RIGHT_TO_LEFT_OPTICAL_FAMILY, THAI_MARK_FAMILY, right_to_left_optical_font, thai_mark_font};
    let db = FontDb::global();
    db.add_font(thai_mark_font().unwrap());
    db.add_font(right_to_left_optical_font().unwrap());
    let thai = CharStyle { font_family: THAI_MARK_FAMILY.into(), ..CharStyle::default() };
    let hebrew = CharStyle { font_family: RIGHT_TO_LEFT_OPTICAL_FAMILY.into(), ..CharStyle::default() };
    // The Thai type of the first run, and whether the fonts draw the whole line.
    for (first, refused, alike) in [("\u{E01}\u{E49}", false, true), ("\u{E01}\u{E49}", true, false), ("\u{E01}", false, false)] {
        let mut t = TextObject::point(Point::new(20.0, 20.0), first, thai.clone());
        t.runs.push(TextRun::new("AV ", CharStyle { size: thai.size * 2.0, ..thai.clone() }));
        t.runs.push(TextRun::new("\u{5D0}\u{5D1}", hebrew.clone()));
        let lay = vectorcraft_text::layout(db, &t);
        let pair = lay.glyphs.iter().find(|g| g.run == 1).unwrap();
        assert!(pair.advance < pair.width - 0.1 && lay.glyphs.iter().any(|g| g.rtl), "the font kerns the pair");
        let fonts = FontsWithLayout::of(&t, &lay, |_| refused, |_| false);
        assert_eq!(embedded_fonts_draw_bidi(&t, &lay, &fonts), alike, "{first}, {refused}");
    }
    for (second, alike) in [("AV ", false), ("\tV ", true)] {
        let mut t = TextObject::point(Point::new(20.0, 20.0), "\u{E01}\u{E49}", thai.clone());
        t.runs.push(TextRun::new(second, CharStyle { size: thai.size * 2.0, ..thai.clone() }));
        t.runs.push(TextRun::new("\u{5D0}\u{5D1}", hebrew.clone()));
        let mut lay = vectorcraft_text::layout(db, &t);
        lay.glyphs.iter_mut().find(|g| g.run == 1).unwrap().gid = 0;
        let fonts = FontsWithLayout::of(&t, &lay, |_| false, |_| false);
        assert_eq!(embedded_fonts_draw_bidi(&t, &lay, &fonts), alike, "{second:?} without a glyph for its first character");
    }
}

/// The canvas draws an underline from the first glyph of its run on the line, at the height of that
/// glyph's pen: a mark that the font moves from its letter leaves the line where it is.
#[test]
fn an_underline_is_as_far_off_as_the_first_glyphs_pen_puts_it() {
    let db = FontDb::global();
    let lined = CharStyle { underline: true, baseline_shift: 2.0, ..style() };
    for (text, bidi) in [("gypsy", false), ("\u{5D0}\u{5D1} abc", true)] {
        let t = TextObject::point(Point::new(20.0, 20.0), text, lined.clone());
        let mut lay = vectorcraft_text::layout(db, &t);
        let top_of = |lay: &vectorcraft_text::TextLayout| {
            let bars = vectorcraft_text::decorations(lay, db, &t);
            assert_eq!(bars.len(), 1, "{text}");
            craft_geom::kurbo::Shape::bounding_box(&bars[0].1).y0
        };
        let unmoved = top_of(&lay);
        // The font raises the glyph by 3 pt from its pen.
        let first = &mut lay.glyphs[0];
        let pen = first.xf * first.pivot;
        first.xf = Affine::translate((0.0, -3.0)) * first.xf;
        first.pivot = first.xf.inverse() * pen;
        let top = top_of(&lay);
        assert!((top - unmoved).abs() < 1e-9, "{text}: {top}, {unmoved} without the move");
        let seg = if bidi { bidi_lines(&t, &lay).unwrap().1.remove(0).segs.remove(0) } else { text_lines(&t, &lay, false).remove(0).segs.remove(0) };
        let below = seg.decoration_metrics(&lined).unwrap().underline_offset * lined.size;
        assert!((seg.y - lined.baseline_shift + below - top).abs() < 1e-9, "{text}: {below} below the baseline for a line at {top}");
    }
}

/// The canvas draws a run that other characters part with a line for each part, by the first glyph of
/// the part. One `<tspan>` can't give two of them: where they differ, the reader chooses.
#[test]
fn a_parted_run_gives_the_line_its_parts_share() {
    let db = FontDb::global();
    // Drawn as "ab ", the two letters of the other run, the run's letter and " cd".
    let mut t = TextObject::point(Point::new(20.0, 20.0), "ab \u{5D0}", CharStyle { underline: true, ..style() });
    t.runs.push(TextRun::new("\u{5D1}\u{5D2} cd", style()));
    t.para.direction = Some(vectorcraft_doc::ParaDirection::LeftToRight);
    let mut lay = vectorcraft_text::layout(db, &t);
    let first = lay.glyphs[0].font_id;
    let after = lay.glyphs.iter().position(|g| g.run == 1).unwrap();
    let part = after + lay.glyphs[after..].iter().position(|g| g.run == 0).unwrap();
    let other = db.resolve("Inter", "Regular").unwrap().0.id();
    for (font, shared) in [(first, true), (other, false)] {
        lay.glyphs[part].font_id = font;
        assert_eq!(vectorcraft_text::decorations(&lay, db, &t).len(), 2, "{shared}");
        let by = runs_lines_by(&lay, &lay.lines[0]);
        assert_eq!(by[&0].map(|(font, _)| font), shared.then_some(first), "{by:?}");
    }
}

/// Pattern definitions keep independent artwork attributes when first used by a frame.
#[test]
fn review13_frame_pattern_preserves_tile_attributes() {
    for framed in [false, true] {
        let mut d = Document::new(200.0, 100.0);
        let mut tile = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        tile.edit_attrs(|a| {
            a.classes.push("tile-art".into());
            a.data.push(("source".into(), "tile".into()));
        });
        d.patterns.push(vectorcraft_doc::PatternDef::new("Tile", vec![Arc::new(tile)]));
        let ap = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY }, Paint::None, 0.0);
        let mut n = if framed {
            let mut t = point("Hi");
            t.kind = TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 80.0)) };
            t.type_path_paint = Some(Box::new(ap));
            Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)))
        } else {
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 160.0, 80.0)), ap)
        };
        n.name = Some("pattern-owner".into());
        d.insert(Some(d.layers[0].id), 0, n).unwrap();
        let svg = crate::export(&d, &crate::ExportOptions::default());
        assert_eq!(svg.matches("id=\"pattern-owner\"").count(), 1, "resource export restores the caller's identity scope: {svg}");
        assert!(svg.contains("tile-art") && svg.contains("data-source=\"tile\""), "{svg}");
    }
}

#[test]
fn live_hyphens_write_the_character_in_their_own_face() {
    let db = FontDb::global();
    for (family, character) in [("Svg Unicode Dash", '\u{2010}'), ("Svg Ascii Dash", '-')] {
        db.add_font(vectorcraft_text::test_fonts::limited_font(family, &family.replace(' ', ""), &character.to_string()).unwrap());
        let face = db.face(family, "Regular").unwrap();
        let t = point("a");
        let mut lay = vectorcraft_text::layout(db, &t);
        let g = &mut lay.glyphs[0];
        g.len = 0;
        g.font_id = face.id();
        g.gid = face.glyph_for(character);
        let lines = text_lines(&t, &lay, false);
        assert_eq!(lines.iter().flat_map(|l| &l.segs).map(|s| s.text.as_str()).collect::<String>(), character.to_string());
        assert_eq!(drawn_hyphen(&lay.glyphs[0]), Some(character.to_string().as_str()));
    }
}

#[test]
fn a_hyphen_without_a_printable_character_requires_outlines() {
    let db = FontDb::global();
    let family = "Svg Soft Dash";
    db.add_font(vectorcraft_text::test_fonts::limited_font(family, "SvgSoftDash-Regular", "\u{ad}").unwrap());
    let face = db.face(family, "Regular").unwrap();
    let mut lay = vectorcraft_text::layout(db, &point("a"));
    let g = &mut lay.glyphs[0];
    g.len = 0;
    g.font_id = face.id();
    g.gid = face.glyph_for('\u{ad}');
    assert_ne!(g.gid, 0);
    assert_eq!(face.glyph_for('-'), 0);
    assert_eq!(face.glyph_for('\u{2010}'), 0);
    assert_eq!(drawn_hyphen(g), None);
    assert!(lacks_printable_hyphen(g));
}

/// A tatweel the layout adds needs no outlines, but a soft hyphen drawn with the tatweel's glyph does.
#[test]
fn a_soft_hyphen_with_the_tatweels_glyph_requires_outlines() {
    let db = FontDb::global();
    for (family, characters, lacks) in [("Svg Tatweel", "\u{640}", false), ("Svg Tatweel Dash", "\u{640}\u{ad}", true)] {
        db.add_font(vectorcraft_text::test_fonts::one_glyph_font(family, &family.replace(' ', ""), characters).unwrap());
        let face = db.face(family, "Regular").unwrap();
        let mut lay = vectorcraft_text::layout(db, &point("a"));
        let g = &mut lay.glyphs[0];
        g.len = 0;
        g.font_id = face.id();
        g.gid = face.glyph_for('\u{640}');
        assert_ne!(g.gid, 0, "{family}");
        assert_eq!(lacks_printable_hyphen(g), lacks, "{family}");
    }
}
