//! Strokes on type in SVG: character stroke options on live text (and back), runs that differ
//! from the first, and the object's own strokes drawn over the glyph outlines.

use craft_geom::{Affine, Point};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Dash, Document, LineCap, LineJoin, Node, NodeKind, StrokeAlign, StrokeLayer, TextObject, TextRun};
use vectorcraft_svg::{ExportOptions, export, import};

fn text_doc(t: TextObject, items: Vec<AppearanceItem>) -> Document {
    let mut d = Document::new(300.0, 200.0);
    let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    n.appearance.items = items;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    d
}

fn stroked() -> CharStyle {
    CharStyle {
        size: 40.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 2.0,
        stroke_cap: LineCap::Round,
        stroke_join: LineJoin::Round,
        stroke_dash: Some(Dash { pattern: vec![3.0, 1.0], ..Default::default() }),
        ..Default::default()
    }
}

#[test]
fn an_object_stroke_on_type_is_written_with_its_dashes() {
    let mut st = StrokeLayer::new(Paint::solid(Color::rgb8(255, 0, 0)), 3.0);
    st.dash = Some(Dash { pattern: vec![4.0, 2.0], ..Default::default() });
    st.opacity = 0.5;
    let t = TextObject::point(Point::new(20.0, 100.0), "Dashed", CharStyle { size: 40.0, ..Default::default() });
    for outline_text in [false, true] {
        let svg = export(&text_doc(t.clone(), vec![AppearanceItem::Stroke(st.clone())]), &ExportOptions { outline_text, ..Default::default() });
        assert!(svg.contains("stroke-dasharray=\"4 2\""), "{svg}");
        assert!(svg.contains("stroke-opacity=\"0.5\""), "{svg}");
        assert_eq!(svg.contains("<text"), !outline_text, "{svg}");
    }
}

#[test]
fn character_stroke_options_round_trip_through_live_text() {
    let svg = export(&text_doc(TextObject::point(Point::new(20.0, 100.0), "Round", stroked()), vec![]), &ExportOptions::default());
    for attr in ["stroke-linecap=\"round\"", "stroke-linejoin=\"round\"", "stroke-dasharray=\"3 1\""] {
        assert!(svg.contains(attr), "{attr}: {svg}");
    }
    let back = import(&svg).unwrap();
    let mut found = None;
    back.walk(|n| {
        if let NodeKind::Text(t) = &n.kind {
            found = Some(t.runs[0].style.clone());
        }
    });
    let st = found.expect("live text comes back");
    assert_eq!((st.stroke_cap, st.stroke_join), (LineCap::Round, LineJoin::Round));
    assert_eq!(st.stroke_dash.map(|d| d.pattern), Some(vec![3.0, 1.0]));
}

#[test]
fn outlined_type_scales_the_glyphs_and_their_strokes_together() {
    for (outline_text, stroke_align) in [(true, StrokeAlign::Center), (true, StrokeAlign::Outside), (false, StrokeAlign::Outside)] {
        let style = CharStyle { stroke_width: 8.0, stroke_align, stroke_dash: None, ..stroked() };
        let bounds = |xf| {
            let mut t = TextObject::point(Point::new(20.0, 40.0), "H", style.clone());
            t.xf = xf * t.xf;
            let svg = export(&text_doc(t, vec![]), &ExportOptions { outline_text, ..Default::default() });
            assert_eq!(svg.contains("<text"), !outline_text, "{svg}");
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            tree.root().abs_stroke_bounding_box()
        };
        let base = bounds(Affine::IDENTITY);
        assert!(base.width() > 8.0 && base.height() > 8.0, "{base:?}");
        for (x, y) in [(2.0, 2.0), (3.0, 0.5)] {
            let scaled = bounds(Affine::scale_non_uniform(f64::from(x), f64::from(y)));
            assert!((scaled.width() - base.width() * x).abs() < 0.05, "{stroke_align:?}: {base:?} at {x}x: {scaled:?}");
            assert!((scaled.height() - base.height() * y).abs() < 0.05, "{stroke_align:?}: {base:?} at {y}x: {scaled:?}");
        }
    }
}

#[test]
fn stretched_character_strokes_keep_their_shape_when_reopened() {
    for (outline_text, stroke_align) in [(true, StrokeAlign::Center), (true, StrokeAlign::Outside), (false, StrokeAlign::Outside)] {
        let style = CharStyle { fill: Paint::None, stroke_width: 8.0, stroke_align, stroke_dash: None, ..stroked() };
        let mut text = TextObject::point(Point::new(20.0, 100.0), "H", style);
        text.xf = Affine::scale_non_uniform(3.0, 0.5) * text.xf;
        let svg = export(&text_doc(text, vec![]), &ExportOptions { outline_text, ..Default::default() });
        let reopened = export(&import(&svg).unwrap(), &ExportOptions::default());
        let bounds = |svg: &str| usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap().root().abs_stroke_bounding_box();
        let (before, after) = (bounds(&svg), bounds(&reopened));
        assert!((before.width() - after.width()).abs() < 0.05, "{stroke_align:?}: {before:?} -> {after:?}");
        assert!((before.height() - after.height()).abs() < 0.05, "{stroke_align:?}: {before:?} -> {after:?}");
    }
}

#[test]
fn art_sized_svg_contains_stroked_type() {
    use kurbo::Shape;
    for (outline_text, stroke_align) in [(true, StrokeAlign::Center), (true, StrokeAlign::Outside), (false, StrokeAlign::Outside)] {
        for x in [0.5, 3.0] {
            let style = CharStyle { fill: Paint::None, stroke_width: 8.0, stroke_align, stroke_dash: None, ..stroked() };
            let mut text = TextObject::point(Point::new(20.0, 100.0), "H", style);
            let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text);
            text.cached_bounds = Some(layout.glyphs.first().unwrap().outline.bounding_box());
            text.xf = Affine::scale_non_uniform(x, 0.5) * text.xf;
            let svg = export(&text_doc(text, vec![]), &ExportOptions { artboard: None, outline_text, ..Default::default() });
            let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
            let (art, size) = (tree.root().abs_stroke_bounding_box(), tree.size());
            assert!(art.left() >= -0.05 && art.right() <= size.width() + 0.05, "{stroke_align:?} at {x}x: {art:?}, {size:?}");
            assert!(art.top() >= -0.05 && art.bottom() <= size.height() + 0.05, "{stroke_align:?} at {x}x: {art:?}, {size:?}");
        }
    }
}

#[test]
fn outlined_tiny_type_keeps_document_space_precision() {
    let style = CharStyle { size: 0.014, stroke_width: 0.001, stroke_dash: None, ..stroked() };
    let mut text = TextObject::point(Point::new(0.02, 0.08), "H", style);
    text.xf = Affine::scale(1000.0) * text.xf;
    let opts = ExportOptions { outline_text: true, ..Default::default() };
    let svg = export(&text_doc(text.clone(), vec![]), &opts);
    text.runs[0].style.stroke = Paint::None;
    let fill_only = export(&text_doc(text, vec![]), &opts);
    let geometry = |svg: &str| usvg::Tree::from_str(svg, &usvg::Options::default()).unwrap().root().abs_bounding_box();
    let (stroked, fill) = (geometry(&svg), geometry(&fill_only));
    assert!((stroked.width() - fill.width()).abs() < 0.01, "{stroked:?} vs {fill:?}");
    assert!((stroked.height() - fill.height()).abs() < 0.01, "{stroked:?} vs {fill:?}");
}

/// `glyph` set at `size` with a stroke of 0.15 times its size, dashed by `dash` (in sizes, fitted to
/// corners), and shown `width` by `height` times larger: the exported outlines.
fn enlarged_glyph(glyph: &str, size: f64, dash: Option<[f64; 2]>, (width, height): (f64, f64)) -> String {
    let stroke_dash = dash.map(|d| Dash { pattern: d.map(|v| v * size).to_vec(), offset: 0.0, align_corners: true });
    let style = CharStyle { size, fill: Paint::None, stroke_width: size * 0.15, stroke_cap: LineCap::Butt, stroke_dash, ..stroked() };
    let mut text = TextObject::point(Point::new(60.0, 80.0), glyph, style);
    text.xf *= Affine::scale_non_uniform(width / size, height / size);
    export(&text_doc(text, vec![]), &ExportOptions { outline_text: true, ..Default::default() })
}

/// The pixels `svg` paints.
fn painted(svg: &str) -> Vec<bool> {
    use craft_svg::tree::draw::resvg;
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).unwrap();
    let mut pixels = resvg::tiny_skia::Pixmap::new(150, 110).unwrap();
    resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixels.as_mut());
    pixels.pixels().iter().map(|p| p.alpha() >= 128).collect()
}

/// Assert that `a` and `b` paint the same pixels, but for 2 in 100.
fn assert_paints_alike(a: &str, b: &str) {
    let (a, b) = (painted(a), painted(b));
    let union = a.iter().zip(&b).filter(|(a, b)| **a || **b).count();
    let difference = a.iter().zip(&b).filter(|(a, b)| a != b).count();
    assert!(union > 100 && difference * 100 < union * 2, "{difference} pixels differ out of {union}");
}

#[test]
fn a_stretched_small_glyph_keeps_the_curves_of_its_stroke() {
    let shown = |size| enlarged_glyph("O", size, None, (42.0, 14.0));
    assert_paints_alike(&shown(0.014), &shown(14.0));
}

#[test]
fn an_evenly_enlarged_small_glyph_keeps_its_fitted_dashes() {
    let shown = |size| enlarged_glyph("O", size, Some([0.3, 0.4]), (56.0, 56.0));
    assert_paints_alike(&shown(0.014), &shown(14.0));
}

/// The canvas draws a dash pattern too fine for the type's own size as a solid line.
#[test]
fn a_stretched_small_glyph_with_too_fine_dashes_has_a_solid_stroke() {
    // Dashes of 0.0000007 pt and gaps of 0.00000098 pt in text space, 0.042 and 0.059 pt as shown.
    let dashed = enlarged_glyph("H", 0.0014, Some([5e-4, 7e-4]), (84.0, 56.0));
    assert_paints_alike(&dashed, &enlarged_glyph("H", 0.0014, None, (84.0, 56.0)));
}

#[test]
fn a_run_without_the_first_runs_stroke_resets_it() {
    let mut t = TextObject::point(Point::new(20.0, 100.0), "Ab", stroked());
    t.runs.push(TextRun { text: "cd".into(), style: CharStyle { size: 40.0, ..Default::default() }, inline: None });
    let svg = export(&text_doc(t, vec![]), &ExportOptions::default());
    let second = svg.split("<tspan").nth(2).expect("a tspan per run");
    assert!(
        second.contains("stroke=\"none\"") && second.contains("stroke-linejoin=\"miter\"") && second.contains("stroke-dasharray=\"none\""),
        "{svg}"
    );
    // Outlined, each run's glyphs carry their own stroke options.
    let svg = export(
        &text_doc(TextObject::point(Point::new(20.0, 100.0), "Ab", stroked()), vec![]),
        &ExportOptions { outline_text: true, ..Default::default() },
    );
    assert!(svg.contains("stroke-linejoin=\"round\"") && svg.contains("stroke-dasharray=\"3 1\""), "{svg}");
}

/// Align Stroke on live type: the text stays live (filled, without the stroke) and the aligned
/// stroke is drawn on the glyph outlines, twice as wide and clipped (inside) or masked (outside),
/// as aligned strokes on paths are; outlined type carries it on its glyphs.
#[test]
fn an_aligned_character_stroke_keeps_the_text_live() {
    for (align, side) in [(StrokeAlign::Outside, "mask=\"url(#"), (StrokeAlign::Inside, "clip-path=\"url(#")] {
        let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, stroke_align: align, ..Default::default() };
        let mut t = TextObject::point(Point::new(20.0, 100.0), "Live", style);
        t.runs.push(TextRun { text: " plain".into(), style: CharStyle { size: 40.0, ..stroked() }, inline: None });
        for outline_text in [false, true] {
            let svg = export(&text_doc(t.clone(), vec![]), &ExportOptions { outline_text, ..Default::default() });
            assert_eq!(svg.contains("<text"), !outline_text, "{svg}");
            assert!(svg.contains("stroke-width=\"4\"") && svg.contains(side), "{align:?} {outline_text}: {svg}");
            if !outline_text {
                let text = &svg[svg.find("<text").unwrap()..svg.find("</text>").unwrap()];
                assert!(!text.contains("stroke-width=\"4\""), "the live text doesn't stroke the aligned run: {text}");
                assert!(text.contains("stroke-width=\"2\""), "a centred run keeps its stroke on the text: {text}");
                assert!(svg[svg.find("</text>").unwrap()..].contains("stroke-width=\"4\""), "the aligned stroke lies over the text");
            }
        }
    }
}
