//! Strokes on type in SVG: character stroke options on live text (and back), runs that differ
//! from the first, and the object's own strokes drawn over the glyph outlines.

use craft_geom::{Affine, Point};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{AppearanceItem, CharStyle, Dash, Document, LineCap, LineJoin, Node, NodeKind, StrokeAlign, StrokeLayer, TextObject, TextRun};
use vectorcraft_svg::{ExportOptions, Profile, export, import};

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

/// The box of the only underline or strikethrough bar of `t`, in the document.
#[track_caller]
fn bar(t: &TextObject) -> craft_geom::Rect {
    use kurbo::Shape;
    let db = vectorcraft_text::FontDb::global();
    let bars = vectorcraft_text::decorations(&vectorcraft_text::layout(db, t), db, t);
    let [(_, bar)] = &bars[..] else { panic!("{} bars", bars.len()) };
    t.xf.transform_rect_bbox(bar.bounding_box())
}

/// Check the colors of points of `d` on the canvas and in its SVG and SVG Tiny exports, with type
/// as outlines.
#[track_caller]
fn assert_drawn_and_written(d: &Document, points: &[(Point, [u8; 4])]) {
    use craft_svg::tree::draw::resvg;
    use vectorcraft_testkit::raster::{Image, channel_diff, render_region};
    let written = |profile| {
        let opts = ExportOptions { profile, outline_text: true, artboard: Some(0), ..Default::default() };
        let tree = resvg::usvg::Tree::from_str(&export(d, &opts), &resvg::usvg::Options::default()).unwrap();
        let mut pixmap = resvg::tiny_skia::Pixmap::new(1200, 800).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(4.0, 4.0), &mut pixmap.as_mut());
        Image { width: 1200, height: 800, rgba: pixmap.data().to_vec() }
    };
    let canvas = render_region(d, craft_geom::Rect::new(0.0, 0.0, 300.0, 200.0), 4.0);
    for (name, img) in [("canvas", canvas), ("SVG", written(Profile::Svg11)), ("SVG Tiny", written(Profile::Tiny12))] {
        for (p, want) in points {
            let got = img.pixel((p.x * 4.0) as u32, (p.y * 4.0) as u32);
            assert!(channel_diff(got, *want) < 24, "{name} at {p:?}: {got:?}, want {want:?}");
        }
    }
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// Where a strikethrough crosses a letter, a stroke outside the type leaves the fill clear, as on
/// the canvas: a stroke of the characters and one of the type object itself.
#[test]
fn an_outside_stroke_stays_off_where_a_strikethrough_crosses_a_letter() {
    let blue = Paint::solid(Color::rgb8(0, 0, 255));
    let fill = CharStyle { size: 120.0, fill: Paint::solid(Color::rgb8(255, 0, 0)), strikethrough: true, ..Default::default() };
    let characters = CharStyle { stroke: blue.clone(), stroke_width: 6.0, stroke_align: StrokeAlign::Outside, ..fill.clone() };
    let object = StrokeLayer { align: StrokeAlign::Outside, ..StrokeLayer::new(blue, 6.0) };
    for (style, items) in [(characters, vec![]), (fill, vec![AppearanceItem::Stroke(object)])] {
        let t = TextObject::point(Point::new(60.0, 150.0), "I", style);
        // The middle of the bar is in the stem of the letter, and the stroke runs around its end.
        let bar = bar(&t);
        let (crossing, beside) = (bar.center(), Point::new(bar.x0 - 3.0, bar.center().y));
        assert_drawn_and_written(&text_doc(t, items), &[(crossing, RED), (beside, BLUE)]);
    }
}

/// The clip outside parts too thin to unite at their own size is exact in SVG Tiny when a pattern or
/// the type's transform enlarges them.
#[test]
fn a_tiny_clip_outside_a_shape_is_as_fine_as_its_size_on_the_page() {
    use craft_geom::{Rect, shapes};
    let inexact = |d: &Document, outline_text: bool| {
        let opts = ExportOptions { profile: Profile::Tiny12, outline_text, artboard: Some(0), ..Default::default() };
        let out = vectorcraft_svg::export_full(d, &opts, None);
        assert!(out.svg.contains("clip-rule=\"evenodd\""), "a clip outside the shape");
        out.warnings.iter().any(|w| w == vectorcraft_doc::stroke_geometry::OUTSIDE_CLIP_INEXACT)
    };
    for (scale, want) in [(1.0, true), (100.0, false)] {
        // Bars that cross in the middle of a 100 pt tile.
        let mut cross = shapes::rectangle(Rect::new(0.0, 49.9998, 100.0, 50.0002));
        cross.subpaths.extend(shapes::rectangle(Rect::new(49.9998, 0.0, 50.0002, 100.0)).subpaths);
        let mut look = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 0.01);
        look.stroke_mut().unwrap().align = StrokeAlign::Outside;
        let art = Node::path(vectorcraft_doc::NodeId(0), cross, look);
        let mut d = Document::new(80.0, 80.0);
        let mut tile = vectorcraft_doc::PatternDef::new("Tile", vec![std::sync::Arc::new(art)]);
        tile.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        d.patterns.push(tile);
        let xf = Affine::translate((40.0, 40.0)) * Affine::scale(scale) * Affine::translate((-50.0, -50.0));
        let fill = vectorcraft_doc::Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf }, Paint::None, 0.0);
        let square = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), fill);
        d.insert(d.default_layer(), 0, square).unwrap();
        assert_eq!(inexact(&d, false), want, "a tile drawn {scale} times as large");
    }
    for (scale, want) in [(1.0, true), (200.0, false)] {
        // A strikethrough 0.0005 pt thick crosses two letters 100 pt apart.
        let style = CharStyle {
            size: 0.01,
            tracking: 1e7,
            strikethrough: true,
            stroke: Paint::solid(Color::BLACK),
            stroke_width: 0.001,
            stroke_align: StrokeAlign::Outside,
            ..Default::default()
        };
        let mut t = TextObject::point(Point::new(60.0, 150.0), "II", style);
        t.xf *= Affine::scale(scale);
        let d = text_doc(t, vec![]);
        for outline_text in [false, true] {
            assert_eq!(inexact(&d, outline_text), want, "type drawn {scale} times as large, outlined: {outline_text}");
        }
    }
}

/// An underline reaches under trailing spaces, past the type's bounds: a stroke outside the type is
/// drawn around it there, and leaves its fill clear.
#[test]
fn an_outside_stroke_reaches_an_underline_under_trailing_spaces() {
    let style = CharStyle {
        size: 60.0,
        fill: Paint::solid(Color::rgb8(255, 0, 0)),
        stroke: Paint::solid(Color::rgb8(0, 0, 255)),
        stroke_width: 6.0,
        stroke_align: StrokeAlign::Outside,
        stroke_join: LineJoin::Round,
        underline: true,
        ..Default::default()
    };
    let t = TextObject::point(Point::new(20.0, 100.0), "I        ", style);
    let bar = bar(&t);
    let type_box = t.xf.transform_rect_bbox(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    assert!(type_box.x1 + 20.0 < bar.x1, "the underline passes the type's bounds: {bar:?}, {type_box:?}");
    let (inside, below) = (Point::new(bar.x1 - 10.0, bar.center().y), Point::new(bar.x1 - 10.0, bar.y1 + 3.0));
    assert_drawn_and_written(&text_doc(t, vec![]), &[(inside, RED), (below, BLUE)]);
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

#[test]
fn a_stretched_small_glyph_keeps_the_curves_of_its_stroke() {
    use craft_svg::tree::draw::resvg;
    let ink = |size| {
        let style = CharStyle { size, fill: Paint::None, stroke_width: size * 0.15, stroke_dash: None, ..stroked() };
        let mut text = TextObject::point(Point::new(60.0, 80.0), "O", style);
        text.xf *= Affine::scale_non_uniform(42.0 / size, 14.0 / size);
        let svg = export(&text_doc(text, vec![]), &ExportOptions { outline_text: true, ..Default::default() });
        let tree = resvg::usvg::Tree::from_str(&svg, &resvg::usvg::Options::default()).unwrap();
        let mut pixels = resvg::tiny_skia::Pixmap::new(150, 110).unwrap();
        resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixels.as_mut());
        pixels.pixels().iter().map(|p| p.alpha() >= 128).collect::<Vec<_>>()
    };
    let (tiny, ordinary) = (ink(0.014), ink(14.0));
    let union = tiny.iter().zip(&ordinary).filter(|(a, b)| **a || **b).count();
    let difference = tiny.iter().zip(&ordinary).filter(|(a, b)| a != b).count();
    assert!(union > 100 && difference * 100 < union * 2, "{difference} pixels differ out of {union}");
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
