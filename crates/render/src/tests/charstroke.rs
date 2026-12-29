//! Strokes on type: character strokes take their join, cap and dashes, and object strokes on type
//! take every stroke option, as path strokes do.

use craft_geom::{PathData, Point};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::text::{CharStyle, TextKind, TextObject};
use vectorcraft_doc::{AppearanceItem, AreaFit, Dash, LineJoin, Node, NodeKind};

use crate::tests_fontchange::fonts_steady;
use crate::*;

const SIZE: u32 = 200;

/// 120 pt `text` with its baseline at (40, 150), on a 200×200 page.
fn text_doc(text: &str, style: CharStyle, items: Vec<AppearanceItem>) -> (Document, NodeId) {
    let mut d = Document::new(SIZE as f64, SIZE as f64);
    let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(40.0, 150.0), text, CharStyle { size: 120.0, ..style }))));
    n.appearance.items = items;
    n.id = d.alloc_id();
    let id = n.id;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    (d, id)
}

fn render_text(text: &str, style: CharStyle, items: Vec<AppearanceItem>) -> Rendered {
    let (d, _) = text_doc(text, style, items);
    Renderer::new().render(&d, SIZE, SIZE, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
}

fn dark(img: &Rendered, x: u32, y: u32) -> bool {
    let p = img.pixel(x, y);
    (p[0] as u32 + p[1] as u32 + p[2] as u32) < 384
}

/// The box of the dark pixels: (x0, y0, x1, y1).
fn ink(img: &Rendered) -> (u32, u32, u32, u32) {
    let mut b = (u32::MAX, u32::MAX, 0, 0);
    for y in 0..SIZE {
        for x in 0..SIZE {
            if dark(img, x, y) {
                b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
            }
        }
    }
    b
}

fn stroked(join: LineJoin) -> CharStyle {
    CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 16.0, stroke_join: join, ..Default::default() }
}

const OVERLAPPING_GLYPH_FAMILY: &str = "Stroke Contour Test";

fn overlapping_glyph_font() -> Vec<u8> {
    use vectorcraft_text::{FileFontInfo, FileGlyph, build_file_font};

    let mut outline = BezPath::new();
    // An original H with a crossbar whose ends sit inside the two stems.
    for rect in [Rect::new(80.0, 0.0, 210.0, 700.0), Rect::new(490.0, 0.0, 620.0, 700.0), Rect::new(170.0, 280.0, 530.0, 420.0)] {
        outline.extend(rect.to_path(0.1).iter());
    }
    let info = FileFontInfo {
        family: OVERLAPPING_GLYPH_FAMILY.into(),
        style: "Regular".into(),
        postscript: "StrokeContourTest-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        ..Default::default()
    };
    build_file_font(&info, &[FileGlyph { ch: 'H', outline, advance: 700.0 }]).unwrap()
}

fn install_overlapping_glyph_font() {
    static LOADED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    LOADED.get_or_init(|| assert!(vectorcraft_text::FontDb::global().add_font(overlapping_glyph_font()) > 0));
}

#[test]
fn character_and_object_strokes_follow_the_outside_of_overlapping_glyph_contours() {
    let _adding = crate::tests_fontchange::adding_fonts();
    install_overlapping_glyph_font();
    let family = OVERLAPPING_GLYPH_FAMILY;
    let fill = CharStyle { font_family: family.into(), fill: Paint::solid(Color::rgb(0.92, 0.86, 0.76)), ..Default::default() };
    let (mut doc, id) = text_doc("H", fill.clone(), vec![]);
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut renderer = Renderer::new();
    let plain = renderer.render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
    let geom = renderer.texts.used_in(renderer.stamp).next().unwrap().1.clone();
    let fill_bytes = renderer.texts.bytes();
    assert_eq!(fill_bytes, geom.bytes());

    let character = render_text("H", CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 3.0, ..fill }, vec![]);
    doc.node_mut(id).unwrap().appearance.items.push(AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 3.0)));
    let object = renderer.render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
    let reused = &renderer.texts.used_in(renderer.stamp).next().unwrap().1;
    assert!(Arc::ptr_eq(&geom, reused), "adding an object stroke keeps the glyph layout");
    assert!(geom.bytes() > fill_bytes, "normalized outlines add retained path data");
    assert_eq!(renderer.texts.bytes(), geom.bytes(), "the reused geometry is charged after normalization");
    renderer.render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
    assert_eq!(renderer.texts.bytes(), geom.bytes(), "a cache hit keeps the same charge");
    assert_ne!(plain.pixel(60, 108), plain.pixel(0, 0), "the fixture covers the interior point");
    for image in [&character, &object] {
        // Interior at the buried crossbar end, and the outside of the left stem.
        assert_eq!(image.pixel(60, 108), plain.pixel(60, 108));
        assert!(dark(image, 50, 108), "the outer stroke still paints");
    }

    // Two underlined runs, whose glyphs come before the bars of both.
    let underlined = CharStyle { font_family: family.into(), underline: true, ..Default::default() };
    let mut t = TextObject::point(Point::new(40.0, 150.0), "H", underlined.clone());
    t.runs.push(vectorcraft_doc::TextRun::new("H", underlined));
    let geom = text_geom(&t);
    let contours = |p: &BezPath| p.iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
    for run in 0..2 {
        let (drawn, stroked) = (geom.run(run), geom.stroke(Some(run)));
        assert_eq!(stroked.bounding_box(), drawn.bounding_box(), "run {run}: its own glyph and bar");
        assert!(contours(&stroked) < contours(&drawn), "run {run}: the glyph's outside alone");
    }
    assert!(geom.run(0).bounding_box().x0 < geom.run(1).bounding_box().x0, "each run has its own glyph");
}

#[test]
fn expanding_type_keeps_the_stroke_boundary_after_removing_its_row_shadow() {
    let _adding = crate::tests_fontchange::adding_fonts();
    install_overlapping_glyph_font();
    let fill = Paint::solid(Color::rgb(0.92, 0.86, 0.76));
    let black = Paint::solid(Color::BLACK);
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 80, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"}),
        visible: true,
    };
    let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
    for row_stroke in [false, true] {
        let mut style = CharStyle { font_family: OVERLAPPING_GLYPH_FAMILY.into(), fill: fill.clone(), ..Default::default() };
        let row = if row_stroke {
            style.fill = Paint::None;
            let mut stroke = vectorcraft_doc::StrokeLayer::new(black.clone(), 3.0);
            stroke.effects.push(shadow.clone());
            AppearanceItem::Stroke(stroke)
        } else {
            style.stroke = black.clone();
            style.stroke_width = 3.0;
            AppearanceItem::Fill(vectorcraft_doc::FillLayer { effects: vec![shadow.clone()], ..vectorcraft_doc::FillLayer::new(fill.clone()) })
        };
        let (mut doc, id) = text_doc("H", style, vec![row]);
        doc.node_mut(id).unwrap().appearance.set_contents_at(1);
        let live = Renderer::new().render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
        let n = doc.node_mut(id).unwrap();
        let row_raster = effects::has_type_row_raster(n);
        n.appearance.items[0].effects_mut().clear();
        let expanded = effects::expand_outlined_with_type_row_raster(None, n, None, row_raster).unwrap();
        *n = effects::expand_outlined(None, n, None).unwrap();
        let ordinary = Renderer::new().render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
        *doc.node_mut(id).unwrap() = expanded;
        let drawn = Renderer::new().render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
        assert!(!dark(&ordinary, 60, 108), "ordinary expansion strokes the outside of the letter as well");
        assert!(dark(&ordinary, 50, 108), "ordinary expansion paints the boundary");
        assert!(!dark(&live, 60, 108), "the interior is clear on the canvas");
        assert_eq!(drawn.pixel(60, 108), live.pixel(60, 108), "row stroke {row_stroke}: the buried contour stays clear");
        assert!(dark(&drawn, 50, 108), "row stroke {row_stroke}: the boundary still paints");
        if row_stroke {
            assert_eq!(live.pixel(140, 108), [255; 4], "the shadow leaves the buried contour clear too");
            assert_eq!(live.pixel(130, 108), [0, 0, 255, 255], "the shadow follows the outer boundary");
        }
    }
}

#[test]
fn type_row_raster_effects_stroke_the_boundary_of_overlapping_glyph_contours() {
    let _adding = crate::tests_fontchange::adding_fonts();
    install_overlapping_glyph_font();
    let style = CharStyle { font_family: OVERLAPPING_GLYPH_FAMILY.into(), fill: Paint::solid(Color::rgb(0.92, 0.86, 0.76)), ..Default::default() };
    let shadow = vectorcraft_doc::Effect {
        id: "stylize.dropShadow".into(),
        params: serde_json::json!({"x": 80, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"}),
        visible: true,
    };
    let plain = render_text("H", style.clone(), vec![]);
    for appearance_stroke in [false, true] {
        let black = Paint::solid(Color::BLACK);
        let (style, row) = if appearance_stroke {
            let mut stroke = vectorcraft_doc::StrokeLayer::new(black, 3.0);
            stroke.effects.push(shadow.clone());
            (style.clone(), AppearanceItem::Stroke(stroke))
        } else {
            let row = vectorcraft_doc::FillLayer { effects: vec![shadow.clone()], ..vectorcraft_doc::FillLayer::new(style.fill.clone()) };
            let style = CharStyle { stroke: black, stroke_width: 3.0, ..style.clone() };
            (style, AppearanceItem::Fill(row))
        };
        let (mut doc, id) = text_doc("H", style, vec![row]);
        if !appearance_stroke {
            doc.node_mut(id).unwrap().appearance.set_contents_at(1);
        }
        let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
        let image = Renderer::new().render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
        assert_eq!(image.pixel(60, 108), plain.pixel(60, 108), "the stroke leaves the buried contour unpainted");
        assert!(dark(&image, 50, 108), "the outer stroke still paints");
        if appearance_stroke {
            assert_eq!(image.pixel(140, 108), [255; 4], "the shadow leaves the buried contour unpainted");
            let [r, _, b, _] = image.pixel(130, 108);
            assert!(b > r.saturating_add(80), "the outer stroke casts a shadow");
        }
    }
}

/// An Outline Stroke without a width of its own takes that of the 6 pt stroke beside the fill it is on,
/// also where the glyph's overlapping contours give the fill and the stroke paths of their own.
#[test]
fn an_outline_stroke_on_type_with_a_row_shadow_takes_the_width_of_the_stroke() {
    let _adding = crate::tests_fontchange::adding_fonts();
    install_overlapping_glyph_font();
    let effect = |id: &str, params: serde_json::Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let outline = || effect("path.outlineStroke", serde_json::json!({}));
    let shadow =
        || effect("stylize.dropShadow", serde_json::json!({"x": 80, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#0000ff"}));
    let red = Paint::solid(Color::rgb(1.0, 0.0, 0.0));
    let fill = |paint: Paint, effects| AppearanceItem::Fill(vectorcraft_doc::FillLayer { effects, ..vectorcraft_doc::FillLayer::new(paint) });
    // A stroke at 0% opacity leaves the outlined fill in view.
    let clear = || {
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 6.0);
        stroke.opacity = 0.0;
        AppearanceItem::Stroke(stroke)
    };
    let family = || CharStyle { font_family: OVERLAPPING_GLYPH_FAMILY.into(), fill: Paint::None, ..Default::default() };
    let characters = CharStyle { fill: red.clone(), stroke: Paint::solid(Color::BLACK), stroke_width: 6.0, ..family() };
    let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
    // The outer edge of the left stem is at x 49.6: a 1 pt outline does not cover the pixel. An effect on
    // the type reshapes the characters' fill and stroke on the one path of the letters' outside, so there
    // the black stroke covers the outline of the fill.
    let (in_red, in_black) = ([255, 0, 0, 255], [0, 0, 0, 255]);
    for (what, style, items, own, color) in [
        ("an effect on the fill", family(), vec![fill(red.clone(), vec![outline(), shadow()]), clear()], vec![], in_red),
        ("an effect on the type", family(), vec![fill(red, vec![shadow()]), clear()], vec![outline()], in_red),
        ("the characters' own stroke", characters, vec![fill(green, vec![shadow()])], vec![outline()], in_black),
    ] {
        let (mut doc, id) = text_doc("H", style, items);
        let look = &mut doc.node_mut(id).unwrap().appearance;
        look.effects = own;
        // The type's own fills and strokes are below its characters.
        let rows = look.items.len();
        look.set_contents_at(rows);
        let opts = RenderOptions { background: Some([255; 4]), ..Default::default() };
        let image = Renderer::new().render(&doc, SIZE, SIZE, Affine::IDENTITY, &opts);
        assert_eq!(image.pixel(47, 108), color, "{what}");
    }
}

#[test]
fn round_joined_character_strokes_have_no_miter_spikes() {
    // The glyph alone, then stroked 16 pt: a round join reaches at most half the weight past it,
    // the default miter join spikes out further at the sharp corners of the A.
    let glyph = ink(&render_text("A", CharStyle::default(), vec![]));
    let round = ink(&render_text("A", stroked(LineJoin::Round), vec![]));
    let miter = ink(&render_text("A", stroked(LineJoin::Miter), vec![]));
    let reach = |b: (u32, u32, u32, u32)| (glyph.0 - b.0).max(glyph.1 - b.1).max(b.2 - glyph.2).max(b.3 - glyph.3);
    assert!(reach(round) <= 9, "round joins stay within half the weight: {glyph:?} → {round:?}");
    assert!(reach(miter) > reach(round) + 2, "miter joins spike: {miter:?} vs {round:?}");
}

#[test]
fn character_and_object_strokes_on_type_are_dashed() {
    // An "I" without a fill: its outline drawn with 8/8 dashes breaks up along the left stem edge.
    let none = CharStyle { fill: Paint::None, ..Default::default() };
    let dash = Some(Dash { pattern: vec![8.0, 8.0], ..Default::default() });
    let transitions = |img: &Rendered| {
        let (x0, y0, _, y1) = ink(img);
        let col = x0 + 1;
        (y0..y1).filter(|y| dark(img, col, *y) != dark(img, col, y + 1)).count()
    };
    let solid = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 3.0, ..none.clone() };
    assert!(transitions(&render_text("I", solid.clone(), vec![])) <= 2, "a solid stroke is continuous");
    let chars = CharStyle { stroke_dash: dash.clone(), ..solid };
    assert!(transitions(&render_text("I", chars, vec![])) >= 6, "character dashes");
    let mut st = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 3.0);
    st.dash = dash;
    let object = render_text("I", none, vec![AppearanceItem::Stroke(st.clone())]);
    assert!(transitions(&object) >= 6, "object dashes");
    // And its opacity.
    st.opacity = 0.5;
    st.dash = None;
    let half = render_text("I", CharStyle { fill: Paint::None, ..Default::default() }, vec![AppearanceItem::Stroke(st)]);
    let (x0, y0, _, y1) = ink(&render_text("I", CharStyle::default(), vec![]));
    let p = half.pixel(x0, (y0 + y1) / 2);
    assert!(p[0] > 90 && p[0] < 200, "a half-opaque stroke is grey: {p:?}");
}

/// Align Stroke on live type: an outside character stroke paints its whole weight around the
/// glyphs and leaves them unpainted, an inside one stays within them, as on paths.
#[test]
fn aligned_character_strokes_keep_to_their_side_of_the_glyphs() {
    use vectorcraft_doc::StrokeAlign;
    let glyph = ink(&render_text("I", CharStyle::default(), vec![]));
    let reach = |b: (u32, u32, u32, u32)| {
        let d = |a: u32, b: u32| a as i64 - b as i64;
        d(glyph.0, b.0).max(d(glyph.1, b.1)).max(d(b.2, glyph.2)).max(d(b.3, glyph.3))
    };
    let style = |align| CharStyle { fill: Paint::None, stroke_align: align, ..stroked(LineJoin::Round) };
    let centre = render_text("I", style(StrokeAlign::Center), vec![]);
    let outside = render_text("I", style(StrokeAlign::Outside), vec![]);
    let inside = render_text("I", style(StrokeAlign::Inside), vec![]);
    assert!((7..=9).contains(&reach(ink(&centre))), "centred: half the weight past the glyph, {:?}", ink(&centre));
    assert!((15..=17).contains(&reach(ink(&outside))), "outside: the whole weight past the glyph, {:?}", ink(&outside));
    assert!(reach(ink(&inside)) <= 0, "inside: within the glyph, {:?}", ink(&inside));
    let mid = ((glyph.0 + glyph.2) / 2, (glyph.1 + glyph.3) / 2);
    assert!(!dark(&outside, mid.0, mid.1), "an outside stroke leaves the glyph itself unpainted");
    assert!(dark(&inside, mid.0, mid.1), "an inside stroke paints into the glyph");
}

/// A document with 60 pt `text` without a fill and with a 1 pt character stroke, and the type's id.
fn stroked_text_doc(text: &str) -> (Document, NodeId) {
    let mut d = Document::new(SIZE as f64, SIZE as f64);
    let style = CharStyle { size: 60.0, fill: Paint::None, stroke: Paint::solid(Color::BLACK), stroke_width: 1.0, ..Default::default() };
    let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 120.0), text, style))));
    n.id = d.alloc_id();
    let id = n.id;
    let l = d.layers[0].id;
    d.insert(Some(l), 0, n).unwrap();
    (d, id)
}

/// The character stroke outlines that `r` keeps and that its last frame made or used.
fn character_outlines(r: &Renderer) -> Vec<Arc<BezPath>> {
    r.char_strokes.used_in(r.stamp).map(|(_, outline)| outline.clone()).collect()
}

/// The outlines of type that changes in every frame (an animation) go within a few frames: the
/// renderer keeps no more than the last few frames' strokes, however long it runs.
#[test]
fn the_character_strokes_of_type_that_changes_in_every_frame_go() {
    let _fonts = fonts_steady();
    let (mut d, id) = stroked_text_doc("Type");
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    for i in 0..40 {
        if let Some(Node { kind: NodeKind::Text(t), .. }) = d.node_mut(id) {
            t.xf = Affine::translate((f64::from(i), 0.0));
        }
        r.render(&d, SIZE, SIZE, Affine::IDENTITY, &opts);
    }
    assert!(r.char_strokes.len() <= 4, "{} outlines kept", r.char_strokes.len());
}

/// A character stroke is expanded once: the next frame of the same view draws the outline the
/// first made. A change of the zoom level or of the text expands it again.
#[test]
fn character_stroke_outlines_are_kept_between_frames() {
    let _fonts = fonts_steady();
    let (mut d, id) = stroked_text_doc("Type");
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    r.render(&d, SIZE, SIZE, Affine::IDENTITY, &opts);
    let first = character_outlines(&r);
    assert_eq!(first.len(), 1, "the outline of the one run's stroke");
    r.render(&d, SIZE, SIZE, Affine::IDENTITY, &opts);
    let again = character_outlines(&r);
    assert!(again.len() == 1 && Arc::ptr_eq(&again[0], &first[0]), "the second frame draws the outline the first made");
    r.render(&d, SIZE, SIZE, Affine::translate((-40.0, -300.0)) * Affine::scale(4.0), &opts);
    let zoomed = character_outlines(&r);
    assert!(zoomed.len() == 1 && !Arc::ptr_eq(&zoomed[0], &first[0]), "zoomed in 4×, it is expanded again");
    if let Some(Node { kind: NodeKind::Text(t), .. }) = d.node_mut(id) {
        t.runs[0].text = "Typo".into();
    }
    r.render(&d, SIZE, SIZE, Affine::IDENTITY, &opts);
    let changed = character_outlines(&r);
    assert!(changed.len() == 1 && !Arc::ptr_eq(&changed[0], &first[0]), "the changed text is expanded again");
}

#[test]
fn moving_type_reuses_character_strokes_without_changing_pixels() {
    let _fonts = fonts_steady();
    let (mut d, id) = stroked_text_doc("Type");
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    r.render(&d, SIZE, SIZE, Affine::IDENTITY, &opts);
    let first = character_outlines(&r);
    assert_eq!(first.len(), 1);
    if let Some(Node { kind: NodeKind::Text(t), .. }) = d.node_mut(id) {
        t.xf = Affine::translate((10.0, 0.0)) * t.xf;
    }
    let moved = r.render(&d, SIZE, SIZE, Affine::IDENTITY, &opts);
    let again = character_outlines(&r);
    assert!(again.len() == 1 && Arc::ptr_eq(&again[0], &first[0]), "a move reuses the character stroke outline");
    assert_eq!(moved.pixels, Renderer::new().render(&d, SIZE, SIZE, Affine::IDENTITY, &opts).pixels);
    // The entry moved to the node shown, so the next frames find it without comparing the text.
    let node = d.node_arc(id).unwrap();
    assert!(r.texts.contains_key(&(Arc::as_ptr(node) as usize)), "kept under the moved node");
    assert_eq!(r.texts.len(), 1, "and not also under the old one");
}

#[test]
fn scaling_fitted_area_type_rebuilds_its_glyph_geometry() {
    let _fonts = fonts_steady();
    // 2 pt type, drawn 20× zoomed in. Shrink Text to Fit steps the size in tenths of a document
    // point, so at 2 pt and at 3 pt it fits the same words at different fractions of full size.
    let (mut d, id) = stroked_text_doc("Type");
    if let Some(Node { kind: NodeKind::Text(t), .. }) = d.node_mut(id) {
        t.xf = Affine::IDENTITY;
        t.runs[0].style.size = 2.0;
        t.runs[0].style.stroke_width = 0.05;
        t.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 3.0, 3.0).to_path(0.1)) };
        t.area.fit = AreaFit::ShrinkText { min_percent: 30.0 };
    }
    let text = |d: &Document| match d.node(id).map(|n| &n.kind) {
        Some(NodeKind::Text(t)) => (**t).clone(),
        _ => panic!("the text object"),
    };
    let fit = |d: &Document| vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &text(d)).fit_scale;
    let view = Affine::scale(20.0);
    let opts = RenderOptions::default();
    let mut r = Renderer::new();
    r.render(&d, SIZE, SIZE, view, &opts);
    let first = r.texts.used_in(r.stamp).next().unwrap().1.clone();
    let before = fit(&d);
    if let Some(Node { kind: NodeKind::Text(t), .. }) = d.node_mut(id) {
        t.xf = Affine::scale(1.5) * t.xf;
    }
    let after = fit(&d);
    assert!(before > 0.3 && before < 1.0 && after > 0.3 && after < 1.0, "it fits above the minimum both times: {before}, {after}");
    assert!((before - after).abs() > 0.01, "the scale changes the fitted size: {before}, {after}");
    let scaled = r.render(&d, SIZE, SIZE, view, &opts);
    let again = r.texts.used_in(r.stamp).next().unwrap().1.clone();
    assert!(!Arc::ptr_eq(&first, &again), "changing area type's scale lays it out again");
    assert_eq!(scaled.pixels, Renderer::new().render(&d, SIZE, SIZE, view, &opts).pixels);
    // The words set at the earlier fit, which reusing the earlier layout would draw, draw other pixels.
    let mut stale = d.clone();
    if let Some(Node { kind: NodeKind::Text(t), .. }) = stale.node_mut(id) {
        **t = vectorcraft_text::scaled(t, before);
    }
    assert_eq!(fit(&stale), 1.0, "the earlier fit's words fit as they are");
    assert_ne!(scaled.pixels, Renderer::new().render(&stale, SIZE, SIZE, view, &opts).pixels, "the new fit changes the pixels");
}

/// Frames that draw character strokes from the cache draw the same pixels, and what a renderer
/// draws whose glyph cache has no room, so that it expands them in every frame: exactly at 100%,
/// where both take a tolerance of 1/4 device pixel, and within antialiasing at 105% and 150%,
/// where the cache takes 1/8 device pixel and the frames without it about 1/4 and 1/6.
#[test]
fn cached_character_strokes_draw_what_uncached_ones_draw() {
    let _fonts = fonts_steady();
    let (d, _) = stroked_text_doc("Type");
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    for (zoom, most) in [(1.0, 0), (1.05, 24), (1.5, 24)] {
        let view = Affine::scale(zoom);
        let mut r = Renderer::new();
        let first = r.render(&d, SIZE, SIZE, view, &opts).pixels;
        assert!(r.render(&d, SIZE, SIZE, view, &opts).pixels == first, "{zoom}×: the cached frames match");
        let mut uncached = Renderer::new();
        uncached.texts = FrameCache::new(0, 0);
        let plain = uncached.render(&d, SIZE, SIZE, view, &opts).pixels;
        assert!(character_outlines(&uncached).is_empty());
        let diff = first.iter().zip(&plain).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
        assert!(diff <= most, "{zoom}×: cached and uncached frames differ by {diff}");
        assert!(plain.iter().any(|&c| c < 128), "{zoom}×: the strokes show");
    }
}

/// A mitered character stroke can paint past its type's visual bounds. The bounds that culling and
/// offscreen images use leave room for it in symbols, live objects and clip groups, as they do for
/// the type itself. Bounds of the drawn art hold the spikes drawn without that room, and type that
/// stays in its box gets none.
#[test]
fn cull_bounds_leave_room_for_the_miters_of_type_inside_other_objects() {
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::{RepeatSpec, Symbol};

    let _fonts = fonts_steady();
    let mitered = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    for (style, spikes) in [(mitered, true), (CharStyle::default(), false)] {
        let mut d = Document::new(400.0, 400.0);
        let mut type_at = |x: f64| {
            let mut t = TextObject::point(Point::new(x, 100.0), "V", CharStyle { size: 40.0, ..style.clone() });
            t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
            Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))))
        };
        let (first, second) = (type_at(40.0), type_at(200.0));
        d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: first.clone() });
        let instance =
            |d: &mut Document, symbol: &str| Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY });
        let placed = instance(&mut d, "Type");
        d.symbols.push(Symbol { dynamic: false, name: "Nested".into(), art: Arc::new(placed.clone()) });
        let nested = instance(&mut d, "Nested");
        let mut clip = Node::group(d.alloc_id(), vec![first.clone(), second.clone()]);
        clip.set_clips(true);
        let warp = EnvelopeKind::Warp { style: "arc".into(), bend: 30.0, h: 0.0, v: 0.0, horizontal: true, version: 0 };
        let envelope = NodeKind::Envelope {
            content: vec![first.clone()],
            kind: Box::new(warp),
            fidelity: 50.0,
            editing: false,
            options: Default::default(),
            frame: Box::new(Affine::IDENTITY),
        };
        let blend = NodeKind::Blend { children: vec![first.clone(), second], spec: Default::default() };
        let repeat = NodeKind::Repeat(RepeatSpec::radial(vec![first.clone()], 4, Some(40.0)));
        let of_instances = NodeKind::Repeat(RepeatSpec::radial(vec![Arc::new(placed.clone())], 4, Some(40.0)));
        let mut objects = vec![("symbol", placed), ("nested symbol", nested), ("clip group", clip)];
        for (name, kind) in [("envelope", envelope), ("blend", blend), ("repeat", repeat), ("repeat of a symbol", of_instances)] {
            objects.push((name, Node::new(d.alloc_id(), kind)));
        }

        let symbols = d.symbol_boxes();
        let visual = first.visual_bounds_with(&symbols).unwrap();
        let room = visual.x0 - crate::fx::cull_bounds(&symbols, &first).unwrap().x0;
        assert_eq!(room > 30.0, spikes, "the type's own bounds leave {room} pt past the stroke's half weight");
        let letters = crate::effects::outline_text(&first).unwrap().visual_bounds().unwrap();
        let past = visual.x0 - letters.x0;
        assert_eq!(past > 1.0, spikes, "the letters {letters:?} pass the left of the visual bounds {visual:?} by {past} pt");
        for (name, n) in &objects {
            let visual = n.visual_bounds_with(&symbols).unwrap();
            let culled = crate::fx::cull_bounds(&symbols, n).unwrap();
            if spikes {
                let grown = visual.inflate(room - 1e-6, room - 1e-6);
                assert!(culled.contains_rect(grown), "{name}: {culled:?} leaves the type's {room} pt past {visual:?}");
            } else if matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Group { .. } | NodeKind::Envelope { .. }) {
                assert_eq!(culled, visual, "{name}: type that stays in its box adds no room");
            }
            let drawn = crate::bounds::drawn_bounds_with(&symbols, n).unwrap();
            if spikes {
                // The copies and steps of a live object draw the spikes on any side of its box.
                let live = vectorcraft_doc::live::is_live(n);
                let held = if live { visual.inflate(past, past) } else { visual.union(letters) };
                assert!(drawn.inflate(1e-6, 1e-6).contains_rect(held), "{name}: {drawn:?} holds the spikes {past} pt past {visual:?}");
            }
            if matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Group { .. }) {
                if spikes {
                    assert!(drawn.x0 > culled.x0 + 20.0, "{name}: the drawn art {drawn:?} is measured without the room of {culled:?}");
                } else {
                    assert_eq!(drawn, visual, "{name}: type that stays in its box adds nothing to the drawn art");
                }
            }
        }
    }
}

/// `t` on a 400×400 page, with the bounds and the ink of its layout kept.
fn laid_out(mut t: TextObject) -> (Document, Node) {
    let (laid, ink) = vectorcraft_text::layout_and_ink(vectorcraft_text::FontDb::global(), &t);
    (t.cached_bounds, t.cached_ink) = (Some(laid.bounds), Some((laid.bounds, ink)));
    let mut d = Document::new(400.0, 400.0);
    let n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    (d, n)
}

/// The box Rasterize takes for type holds the miter spikes and the moved underline and strikethrough
/// bars that the renderer draws, and ends at them. A bevel join and bars inside the type's lines leave
/// the box as it is.
#[test]
fn the_drawn_box_of_type_ends_at_the_spikes_and_bars_it_draws() {
    let _fonts = fonts_steady();
    let at_100 = |join| CharStyle { size: 100.0, ..stroked(join) };
    let at_40 = CharStyle { size: 40.0, ..Default::default() };
    let cases = [
        ("a miter join", "V", at_100(LineJoin::Miter), true),
        ("a bevel join", "V", at_100(LineJoin::Bevel), false),
        ("an underline", "nnn", CharStyle { underline: true, ..at_40.clone() }, false),
        ("a lowered underline", "nnn", CharStyle { underline: true, baseline_shift: -80.0, ..at_40.clone() }, true),
        ("a raised strikethrough", ".", CharStyle { strikethrough: true, baseline_shift: 80.0, ..at_40 }, true),
    ];
    for (what, text, style, past) in cases {
        let (mut d, n) = laid_out(TextObject::point(Point::new(120.0, 220.0), text, style));
        let (visual, drawn) = (n.visual_bounds().unwrap(), crate::drawn_bounds(&d, &n).unwrap());
        let layer = d.layers[0].id;
        d.insert(Some(layer), 0, n).unwrap();
        let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
        let img = Renderer::new().render(&d, 400, 400, Affine::IDENTITY, &opts);
        let (mut x, mut y) = ((400, 0), (400, 0));
        for (px, py) in (0..400).flat_map(|py| (0..400).map(move |px| (px, py))).filter(|(px, py)| dark(&img, *px, *py)) {
            (x, y) = ((x.0.min(px), x.1.max(px + 1)), (y.0.min(py), y.1.max(py + 1)));
        }
        let ink = Rect::new(f64::from(x.0), f64::from(y.0), f64::from(x.1), f64::from(y.1));
        assert!(ink.width() > 1.0 && drawn.inflate(1.0, 1.0).contains_rect(ink), "{what}: {drawn:?} holds the drawn pixels {ink:?}");
        if !past {
            assert_eq!(drawn, visual, "{what}: the type stays in its box");
            continue;
        }
        let sides = [
            ("left", visual.x0 - drawn.x0, ink.x0 - drawn.x0),
            ("top", visual.y0 - drawn.y0, ink.y0 - drawn.y0),
            ("right", drawn.x1 - visual.x1, drawn.x1 - ink.x1),
            ("bottom", drawn.y1 - visual.y1, drawn.y1 - ink.y1),
        ];
        assert!(sides.iter().any(|(_, past, _)| *past > 1.0), "{what}: {drawn:?} grows past {visual:?}");
        for (side, _, spare) in sides.into_iter().filter(|(_, past, _)| *past > 1e-6) {
            assert!(spare < 2.0, "{what}, {side}: {drawn:?} ends {spare} pt past the drawn pixels {ink:?}");
        }
    }
}

/// Mitered type in an area, on a path, turned and scaled unevenly, and type with a stroke of its own
/// over its characters' strokes, is measured by its outlines, alone and in a group, a clip group and
/// a symbol instance.
#[test]
fn the_drawn_box_of_placed_type_holds_its_spikes() {
    use vectorcraft_doc::{Appearance, Symbol};

    let _fonts = fonts_steady();
    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    let kind = |kind: TextKind, xf: Affine| TextObject { kind, xf, ..TextObject::point(Point::ZERO, "V", style.clone()) };
    let area = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, 60.0, 60.0).to_path(0.1)) };
    let mut line = BezPath::new();
    line.move_to((0.0, 0.0));
    line.line_to((100.0, 0.0));
    let on_path = TextKind::OnPath { path: PathData::from_bezpath(&line), start: 0.0, end: None };
    let place = Affine::translate((150.0, 150.0));
    let cases = [
        ("area type", kind(area, place), 0.0),
        ("type on a path", kind(on_path, place), 0.0),
        ("turned type", kind(TextKind::Point, place * Affine::rotate(std::f64::consts::FRAC_PI_2)), 0.0),
        ("unevenly scaled type", kind(TextKind::Point, place * Affine::scale_non_uniform(2.0, 1.0)), 0.0),
        // Its miter limit reaches no farther than the half weight of the characters' strokes.
        ("type with a stroke of its own", kind(TextKind::Point, place), 0.2),
    ];
    for (what, t, own) in cases {
        let (mut d, mut n) = laid_out(t);
        if own > 0.0 {
            *n.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), own);
        }
        let letters = crate::effects::outline_text(&n).unwrap().visual_bounds().unwrap();
        let visual = n.visual_bounds().unwrap();
        assert!(!visual.inflate(0.5, 0.5).contains_rect(letters), "{what}: the spikes {letters:?} pass {visual:?}");
        let text = Arc::new(n);
        d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: text.clone() });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
        let group = Node::group(d.alloc_id(), vec![text.clone()]);
        let mut clip = Node::group(d.alloc_id(), vec![text.clone(), text.clone()]);
        clip.set_clips(true);
        let want = visual.union(letters);
        for (holder, n) in [("alone", &*text), ("in a group", &group), ("in a clip group", &clip), ("in a symbol", &instance)] {
            let drawn = crate::drawn_bounds(&d, n).unwrap();
            assert!(drawn.inflate(1e-6, 1e-6).contains_rect(want), "{what} {holder}: {drawn:?} holds {want:?}");
            assert!(want.inflate(1e-6, 1e-6).contains_rect(drawn), "{what} {holder}: {drawn:?} is no larger than {want:?}");
        }
    }
}

/// Type in a group that is a clipping path clips by its glyphs and paints none of its strokes, so the
/// drawn box of the clip group has no room for their miter spikes.
#[test]
fn the_drawn_box_of_a_clip_leaves_out_the_strokes_of_type_in_a_clipping_group() {
    let _fonts = fonts_steady();
    let style = CharStyle { size: 100.0, ..stroked(LineJoin::Miter) };
    let (mut d, n) = laid_out(TextObject::point(Point::new(120.0, 220.0), "V", style));
    let shape = Node::group(d.alloc_id(), vec![Arc::new(n.clone())]);
    let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(50.0, 50.0, 350.0, 350.0)), Default::default());
    let clip = |d: &mut Document, by: Node| {
        let mut clip = Node::group(d.alloc_id(), vec![Arc::new(by), Arc::new(art.clone())]);
        clip.set_clips(true);
        (clip.visual_bounds().unwrap(), crate::drawn_bounds(d, &clip).unwrap())
    };
    let (visual, drawn) = clip(&mut d, n);
    assert!(drawn.x0 < visual.x0 - 1.0, "clipping type paints its strokes: {drawn:?} passes {visual:?}");
    let (visual, drawn) = clip(&mut d, shape);
    assert_eq!(drawn, visual, "type in a clipping group");
    // Round letters have no spikes, and the clip does not paint the weight of their stroke either.
    let style = CharStyle { size: 100.0, ..stroked(LineJoin::Miter) };
    let round = laid_out(TextObject::point(Point::new(120.0, 220.0), "O", style)).1;
    let shape = Node::group(d.alloc_id(), vec![Arc::new(round)]);
    let (visual, drawn) = clip(&mut d, shape);
    assert_eq!(drawn, visual, "round type in a clipping group");
}

/// A compound shape in symbol art draws its area without the character strokes of the type in it, so an
/// instance's drawn box has no room for their miter spikes, also when the shape holds an instance.
/// A lowered underline is part of the area, and so are the strokes of type that the instance stretches,
/// so the box holds them.
#[test]
fn the_drawn_box_of_an_instance_leaves_out_the_strokes_of_type_in_a_compound_shape() {
    use vectorcraft_doc::{Appearance, Symbol};

    let _fonts = fonts_steady();
    let instance_of = |d: &mut Document, name: &str, xf: Affine| {
        let id = d.alloc_id();
        Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf })
    };
    let mitered = CharStyle { size: 100.0, ..stroked(LineJoin::Miter) };
    let underlined = CharStyle { size: 40.0, underline: true, baseline_shift: -80.0, ..Default::default() };
    for (text, style, spikes) in [("V", mitered, true), ("nnn", underlined, false)] {
        for nested in [false, true] {
            let (mut d, n) = laid_out(TextObject::point(Point::new(120.0, 220.0), text, style.clone()));
            let letters = crate::effects::outline_text(&n).unwrap().visual_bounds().unwrap();
            let visual = n.visual_bounds().unwrap();
            assert!(!visual.inflate(1.0, 1.0).contains_rect(letters), "{text}: {letters:?} passes the type's box {visual:?}");
            let c = visual.center();
            let square = Rect::new(c.x - 5.0, c.y - 5.0, c.x + 5.0, c.y + 5.0);
            let mut member = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(square), Appearance::default_art());
            if nested {
                d.symbols.push(Symbol { dynamic: false, name: "Square".into(), art: Arc::new(member) });
                member = instance_of(&mut d, "Square", Affine::IDENTITY);
            }
            let mut shape = Node::group(d.alloc_id(), vec![Arc::new(n), Arc::new(member)]);
            shape.extras_mut().compound_shape = true;
            *shape.appearance = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            d.symbols.push(Symbol { dynamic: false, name: "Shape".into(), art: Arc::new(shape) });
            let stretch = Affine::scale_non_uniform(2.0, 1.0);
            for (placed, xf) in [("in place", Affine::IDENTITY), ("stretched", stretch)] {
                let what = format!("{text} {placed}, with an instance in the shape {nested}");
                let instance = instance_of(&mut d, "Shape", xf);
                let drawn = crate::drawn_bounds(&d, &instance).unwrap();
                let letters = xf.transform_rect_bbox(letters);
                if spikes && xf == Affine::IDENTITY {
                    assert!(drawn.x0 > letters.x0 + 1.0 && drawn.x1 < letters.x1 - 1.0, "{what}: {drawn:?} ends inside the spikes {letters:?}");
                } else {
                    assert!(drawn.inflate(0.1, 0.1).contains_rect(letters), "{what}: {drawn:?} holds {letters:?}");
                }
            }
        }
    }
}

/// The drawn box of a blend, an envelope and a repeat ends at the pixels they paint, to within half the
/// weight of the characters' strokes, over a clip group whose clipping path is a group with type and
/// over a compound shape with type: neither paints those strokes, and nor do the steps of a blend
/// between two of them. The strokes that are painted stay in the box: those of type that is the clipping
/// path itself, those a clipping path or a compound shape has of its own, and those of type that is
/// stretched in a compound shape, which are part of its area.
#[test]
fn the_drawn_box_of_a_live_object_holds_only_the_type_strokes_it_paints() {
    use vectorcraft_doc::live::EnvelopeKind;
    use vectorcraft_doc::{Appearance, RepeatSpec};
    use vectorcraft_text::test_fonts::wedge_type;

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Over {
        ClipByGroup,
        ClipByType,
        ClipByStrokedPath,
        Compound,
        StrokedCompound,
        CompoundOfStretchedType,
    }
    use Over::*;

    // The first use of the wedge adds its font.
    let _adding = crate::tests_fontchange::adding_fonts();
    let black = || Paint::solid(Color::BLACK);
    let filled = || Appearance::basic(black(), Paint::None, 0.0);
    let heavy = |fill: Paint| {
        let mut look = Appearance::basic(fill, black(), 8.0);
        look.stroke_mut().unwrap().miter_limit = 10.0;
        look
    };
    // A wedge that points right, 70 pt long from `x`, with a mitered stroke whose spike is 28 pt long.
    let shape = |d: &mut Document, over: Over, x: f64| {
        let style = CharStyle { stroke: black(), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
        let mut t = wedge_type(Point::new(x, 90.0), style).unwrap();
        if over == CompoundOfStretchedType {
            t.xf *= Affine::scale_non_uniform(1.2, 1.0);
        }
        let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
        if matches!(over, Compound | StrokedCompound | CompoundOfStretchedType) {
            let inside = craft_geom::shapes::rectangle(Rect::new(x + 5.0, 78.0, x + 10.0, 82.0));
            let square = Node::path(d.alloc_id(), inside, filled());
            let mut shape = Node::group(d.alloc_id(), vec![text, Arc::new(square)]);
            shape.extras_mut().compound_shape = true;
            *shape.appearance = if over == StrokedCompound { heavy(black()) } else { filled() };
            return Arc::new(shape);
        }
        let clip = match over {
            ClipByGroup => Arc::new(Node::group(d.alloc_id(), vec![text])),
            ClipByStrokedPath => {
                let mut outline = BezPath::new();
                outline.move_to((x, 70.0));
                outline.line_to((x + 70.0, 80.0));
                outline.line_to((x, 90.0));
                outline.close_path();
                Arc::new(Node::path(d.alloc_id(), PathData::from_bezpath(&outline), heavy(Paint::None)))
            }
            _ => text,
        };
        let art = Node::path(d.alloc_id(), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 400.0, 400.0)), filled());
        let mut group = Node::group(d.alloc_id(), vec![clip, Arc::new(art)]);
        group.set_clips(true);
        Arc::new(group)
    };
    for over in [ClipByGroup, ClipByType, ClipByStrokedPath, Compound, StrokedCompound, CompoundOfStretchedType] {
        for live in ["blend", "envelope", "repeat"] {
            let mut d = Document::new(400.0, 400.0);
            let first = shape(&mut d, over, 40.0);
            let kind = match live {
                "blend" => NodeKind::Blend { children: vec![first, shape(&mut d, over, 160.0)], spec: Default::default() },
                "envelope" => NodeKind::Envelope {
                    content: vec![first],
                    kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 0.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
                    fidelity: 50.0,
                    editing: false,
                    options: Default::default(),
                    frame: Box::new(Affine::IDENTITY),
                },
                _ => NodeKind::Repeat(RepeatSpec::grid(vec![first], 10.0, 10.0)),
            };
            let n = Node::new(d.alloc_id(), kind);
            let what = format!("{live} over {over:?}");
            let (tip, drawn) = (n.geometric_bounds_with(&d.symbol_boxes()).unwrap().x1, crate::drawn_bounds(&d, &n).unwrap());
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, n).unwrap();
            let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
            let img = Renderer::new().render(&d, 400, 400, Affine::IDENTITY, &opts);
            // Every pixel the art touches, as the tips are thin.
            let painted = (0..400_u32).flat_map(|y| (0..400_u32).map(move |x| (x, y))).filter(|&(x, y)| img.pixel(x, y)[0] < 250);
            let pixels = painted.map(|(x, y)| Rect::new(f64::from(x), f64::from(y), f64::from(x + 1), f64::from(y + 1)));
            let ink = pixels.reduce(|a, b| a.union(b)).expect("the art paints");
            assert!(drawn.inflate(1.0, 1.0).contains_rect(ink), "{what}: {drawn:?} holds the painted pixels {ink:?}");
            let paints_spike = !matches!(over, ClipByGroup | Compound);
            if !paints_spike {
                assert!((ink.x1 - tip).abs() < 2.0, "{what}: the art ends at the tip of the wedge {tip}: {ink:?}");
            }
            if over == CompoundOfStretchedType {
                assert!(ink.x1 > tip + 20.0, "{what}: the art ends past the tip of the wedge {tip}: {ink:?}");
            }
            if paints_spike {
                assert!(drawn.x1 > tip + 20.0, "{what}: {drawn:?} has room for the spike past the tip of the wedge {tip}");
            } else {
                assert!(drawn.x1 < ink.x1 + 6.0, "{what}: {drawn:?} ends at the painted pixels {ink:?}");
            }
        }
    }
}

/// Measuring type that stays in its box lays nothing out, however long the type is and whether or not
/// it is underlined, also in a group and a symbol instance. Mitered type is laid out as many times for
/// a long text as for a short one.
#[test]
fn measuring_type_that_stays_in_its_box_lays_nothing_out() {
    use crate::tests_fontchange::with_fonts_unchanged;
    use vectorcraft_doc::Symbol;
    use vectorcraft_text::test_fonts::layouts_on_this_thread;

    let _fonts = fonts_steady();
    let mitered = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 2.0, stroke_miter_limit: 10.0, ..Default::default() };
    let underlined = CharStyle { underline: true, ..Default::default() };
    // How many layouts measuring `words` words of `style` takes alone, in a group and in a symbol.
    let layouts = |style: &CharStyle, words: usize| {
        let (mut d, n) = laid_out(TextObject::point(Point::new(10.0, 20.0), &vec!["Vary"; words].join(" "), style.clone()));
        let text = Arc::new(n);
        d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: text.clone() });
        let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
        let group = Node::group(d.alloc_id(), vec![text.clone()]);
        [&*text, &group, &instance].map(|n| {
            with_fonts_unchanged(|| {
                let before = layouts_on_this_thread();
                assert!(crate::drawn_bounds(&d, n).is_some(), "the type is measured");
                layouts_on_this_thread() - before
            })
        })
    };
    for (what, style) in [("plain", CharStyle::default()), ("underlined", underlined)] {
        for words in [2, 400] {
            assert_eq!(layouts(&style, words), [0, 0, 0], "{what} type of {words} words");
        }
    }
    let short = layouts(&mitered, 2);
    assert!(short.iter().all(|n| *n > 0) && short.len() == 3, "mitered type is outlined: {short:?}");
    assert_eq!(layouts(&mitered, 400), short, "mitered type of 400 words");
}

/// The image of a live Rasterize on a group of mitered type covers the spikes, so its white background
/// is behind them.
#[test]
fn a_live_rasterize_holds_the_spikes_of_the_type_in_it() {
    let _fonts = fonts_steady();
    let style = CharStyle { size: 100.0, ..stroked(LineJoin::Miter) };
    let (mut d, n) = laid_out(TextObject::point(Point::new(120.0, 220.0), "V", style));
    let drawn = crate::drawn_bounds(&d, &n).unwrap();
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(n)]);
    let params = serde_json::json!({"background": "white", "useDocumentResolution": false, "resolution": 72});
    group.appearance.effects.push(vectorcraft_doc::Effect { id: "rasterize".into(), params, visible: true });
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, group).unwrap();
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    let img = Renderer::new().render(&d, 400, 400, Affine::IDENTITY, &opts);
    let (x, y) = ((drawn.x0 + 1.5) as u32, drawn.center().y as u32);
    assert_eq!(img.pixel(x, y)[3], 255, "the image's white background reaches the spikes at ({x}, {y})");
}

/// Symbol cull bounds hold the miters of type in preserved 9-slice corners and dynamic overrides.
#[test]
fn cull_bounds_hold_the_miters_of_sliced_and_overridden_symbol_type() {
    use vectorcraft_doc::{Appearance, Symbol, SymbolNineSlice, SymbolOverride, symbol_overrides::dynamic_art};

    let _fonts = fonts_steady();
    let mut d = Document::new(400.0, 400.0);
    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(40.0, 100.0), "V", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t.clone()))));
    let path = PathData::from_bezpath(&Rect::new(200.0, 200.0, 300.0, 300.0).to_path(0.1));
    let path = Arc::new(Node::path(d.alloc_id(), path, Appearance::default_art()));
    let art = Arc::new(Node::group(d.alloc_id(), vec![text, path]));
    d.symbols.push(Symbol { dynamic: false, name: "Sliced".into(), art: art.clone() });
    d.set_symbol_nine_slice("Sliced", Some(SymbolNineSlice::default()));
    let xf = Affine::scale(0.6);
    let sliced = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Sliced".into(), xf });
    let placed = d.place_symbol_art("Sliced", &art, xf).unwrap();

    for run in &mut t.runs {
        run.style.stroke = Paint::None;
    }
    let art = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    d.symbols.push(Symbol { dynamic: true, name: "Dynamic".into(), art: art.clone() });
    let plain = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Dynamic".into(), xf: Affine::IDENTITY });
    let mut overridden = Node::new(d.alloc_id(), plain.kind.clone());
    overridden.extras_mut().symbol_overrides.push(SymbolOverride { stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() });
    let shown = dynamic_art(&art, &overridden);

    let symbols = d.symbol_boxes();
    let plain_bounds = plain.visual_bounds_with(&symbols);
    assert_eq!(crate::fx::cull_bounds(&symbols, &plain), plain_bounds);
    for (name, instance, art) in [("9-slice", sliced, placed), ("dynamic", overridden, shown)] {
        let culled = crate::fx::cull_bounds(&symbols, &instance).unwrap();
        let placed = crate::fx::cull_bounds(&symbols, &art).unwrap();
        assert!(culled.inflate(1e-6, 1e-6).contains_rect(placed), "{name}: {culled:?} holds the placed art's {placed:?}");
    }
    assert_eq!(crate::fx::cull_bounds(&symbols, &plain), plain_bounds);
}

#[test]
fn branching_overridden_symbols_share_type_reach_measurements() {
    use vectorcraft_doc::{Symbol, SymbolOverride};

    let _fonts = fonts_steady();
    let mut d = Document::new(400.0, 400.0);
    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(40.0, 100.0), "V", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    let art = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    let mut name = "Type".to_string();
    d.symbols.push(Symbol { dynamic: true, name: name.clone(), art });
    for level in 0..20 {
        let children = [0.0, 1.0]
            .into_iter()
            .map(|x| {
                let mut instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name.clone(), xf: Affine::translate((x, 0.0)) });
                instance.extras_mut().symbol_overrides.push(SymbolOverride { opacity: Some(0.5), ..Default::default() });
                Arc::new(instance)
            })
            .collect();
        let art = Arc::new(Node::group(d.alloc_id(), children));
        name = format!("Level {level}");
        d.symbols.push(Symbol { dynamic: true, name: name.clone(), art });
    }
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: name, xf: Affine::IDENTITY });
    let symbols = d.symbol_boxes();
    let visual = instance.visual_bounds_with(&symbols).unwrap();
    let culled = crate::fx::cull_bounds(&symbols, &instance).unwrap();
    assert!(culled.x0 < visual.x0, "cull bounds leave room for the character stroke: {culled:?}");
    assert!(symbols.art_measured() < 2_000, "branching placements share bounded work: {} measurements", symbols.art_measured());
}

/// A Repeater that scales its copies scales the miters of the type in them, and its cull bounds hold
/// every copy as Expand makes it.
#[test]
fn cull_bounds_hold_the_miters_of_a_repeaters_scaled_type() {
    use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec, Symbol};

    let _fonts = fonts_steady();
    let mut d = Document::new(400.0, 400.0);
    let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    let mut t = TextObject::point(Point::new(40.0, 100.0), "V", style);
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    let text = Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))));
    d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: text.clone() });
    let instance = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY }));
    let type_bounds = text.geometric_bounds_with(&d.symbol_boxes()).unwrap();
    let mut appearance = Appearance::default_art();
    appearance.items.push(AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 90.0)));
    let path = PathData::from_bezpath(&type_bounds.to_path(0.1));
    let path = Arc::new(Node::path(d.alloc_id(), path, appearance));
    let art = Arc::new(Node::group(d.alloc_id(), vec![text.clone(), path]));
    d.symbols.push(Symbol { dynamic: false, name: "Type with stroke".into(), art });
    let with_stroke = Arc::new(Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type with stroke".into(), xf: Affine::IDENTITY }));
    {
        let symbols = d.symbol_boxes();
        assert!(with_stroke.visual_bounds_with(&symbols).unwrap().contains_rect(crate::fx::cull_bounds(&symbols, &text).unwrap()));
    }
    let boundary = PathData::from_bezpath(&Rect::new(0.0, 0.0, 200.0, 200.0).to_path(0.1));
    let boundary = Arc::new(Node::path(d.alloc_id(), boundary, Appearance::default_art()));
    for (name, source) in [("type", text), ("a symbol", instance), ("a symbol with a thick stroke", with_stroke)] {
        let mut spec = RepeatSpec::repeater(vec![source], boundary.clone());
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.clipped = false;
        grid.content = 300.0;
        let copies: Vec<_> = spec.expand(Some(&d)).into_iter().map(Arc::new).collect();
        assert!(!copies.is_empty(), "{name}: the Repeater places copies");
        let expanded = Node::group(d.alloc_id(), copies);
        let live = Node::new(d.alloc_id(), NodeKind::Repeat(spec));
        let symbols = d.symbol_boxes();
        let (culled, copies) = (crate::fx::cull_bounds(&symbols, &live).unwrap(), crate::fx::cull_bounds(&symbols, &expanded).unwrap());
        let visual = live.visual_bounds_with(&symbols).unwrap();
        if name != "a symbol with a thick stroke" {
            assert!(copies.x0 < visual.x0 - 40.0, "{name}: the scaled miters reach past the visual bounds: {copies:?}, {visual:?}");
        }
        assert!(culled.inflate(1e-6, 1e-6).contains_rect(copies), "{name}: {culled:?} holds the copies' {copies:?}");
    }
}

/// Blend steps can combine stroke weights and type scales to reach farther than either key.
#[test]
fn cull_bounds_hold_the_miters_of_a_blends_scaled_type() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec, blend::blend_expand};

    let _fonts = fonts_steady();
    let mut d = Document::new(400.0, 400.0);
    let mut type_at = |x: f64, scale: f64, width: f64| {
        let style = CharStyle { size: 40.0, stroke: Paint::solid(Color::BLACK), stroke_width: width, stroke_miter_limit: 10.0, ..Default::default() };
        let mut t = TextObject::point(Point::new(x, 100.0), "V", style);
        t.xf *= Affine::scale(scale);
        t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
        Arc::new(Node::new(d.alloc_id(), NodeKind::Text(Box::new(t))))
    };
    let keys = vec![type_at(40.0, 8.0, 1.0), type_at(300.0, 1.0, 8.0)];
    let spec = BlendSpec { spacing: BlendSpacing::Steps(1), ..Default::default() };
    let steps = blend_expand(&keys, &spec);
    assert!(steps.len() > keys.len());
    let live = Node::new(d.alloc_id(), NodeKind::Blend { children: keys.clone(), spec: Box::new(spec) });
    let symbols = d.symbol_boxes();
    let reach = |n: &Node| {
        let visual = n.visual_bounds_with(&symbols).unwrap();
        let culled = crate::fx::cull_bounds(&symbols, n).unwrap();
        [visual.x0 - culled.x0, visual.y0 - culled.y0, culled.x1 - visual.x1, culled.y1 - visual.y1].into_iter().fold(0.0, f64::max)
    };
    let key_reach = keys.iter().map(|key| reach(key)).fold(0.0, f64::max);
    assert!(steps.iter().any(|step| reach(step) > key_reach), "a step's miters reach farther than either key's");
    let culled = crate::fx::cull_bounds(&symbols, &live).unwrap();
    for step in &steps {
        let bounds = crate::fx::cull_bounds(&symbols, step).unwrap();
        assert!(culled.inflate(1e-6, 1e-6).contains_rect(bounds), "{culled:?} holds the step's {bounds:?}");
    }
}

/// The miter spike of a character stroke in a symbol is drawn when only the spike is in view, and
/// when the symbol is in a group that is drawn into an image of its own size.
#[test]
fn a_symbols_character_stroke_keeps_its_miter_spike_in_views_and_groups() {
    use vectorcraft_doc::Symbol;
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    // A wedge that points right. Its tip ends the glyph's advance, 10 pt above the baseline at 100 pt.
    let mut outline = BezPath::new();
    outline.move_to((0.0, 0.0));
    outline.line_to((700.0, 100.0));
    outline.line_to((0.0, 200.0));
    outline.close_path();
    let family = "Miter Spike Test";
    let info = FileFontInfo {
        family: family.into(),
        style: "Regular".into(),
        postscript: "MiterSpikeTest-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        ..Default::default()
    };
    let font = build_file_font(&info, &[FileGlyph { ch: 'V', outline, advance: 700.0 }]).unwrap();
    let _adding = crate::tests_fontchange::adding_fonts();
    assert!(FontDb::global().add_font(font) > 0);

    let style = CharStyle {
        font_family: family.into(),
        size: 100.0,
        stroke: Paint::solid(Color::BLACK),
        stroke_width: 8.0,
        stroke_miter_limit: 10.0,
        ..Default::default()
    };
    let mut t = TextObject::point(Point::new(40.0, 100.0), "V", style);
    t.cached_bounds = Some(vectorcraft_text::layout(FontDb::global(), &t).bounds);
    let mut d = Document::new(f64::from(SIZE), f64::from(SIZE));
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(art) });
    let instance = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY });
    // The tip is at x 110 and the spike's point at about x 138.
    let visual = instance.visual_bounds_with(&d.symbol_boxes()).unwrap();
    assert!(visual.x1 < 120.0, "the spike is outside the symbol's visual bounds: {visual:?}");

    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let layer = d.layers[0].id;
    let mut alone = d.clone();
    alone.insert(Some(layer), 0, instance.clone()).unwrap();
    let whole = Renderer::new().render(&alone, SIZE, SIZE, Affine::IDENTITY, &opts);
    assert!(dark(&whole, 125, 90), "the spike is drawn");
    let view = Renderer::new().render(&alone, 20, SIZE, Affine::translate((-120.0, 0.0)), &opts);
    assert!(dark(&view, 5, 90), "a view that holds only the spike draws it");

    let mut multiplied = instance;
    multiplied.blend = vectorcraft_color::BlendMode::Multiply;
    let mut group = Node::group(d.alloc_id(), vec![Arc::new(multiplied)]);
    group.opacity = 0.5;
    d.insert(Some(layer), 0, group).unwrap();
    let grouped = Renderer::new().render(&d, SIZE, SIZE, Affine::IDENTITY, &opts);
    let (body, spike) = (grouped.pixel(60, 90), grouped.pixel(125, 90));
    assert!(body[0] < 200, "the group draws the wedge at half strength: {body:?}");
    assert_eq!(spike, body, "the group keeps the spike");
}

/// Area type whose line starts 20 pt left of its frame, with a 1 pt red stroke painted by a 44 pt
/// round nib, is drawn in a view that holds only the brush art along the first letter: alone, in a
/// group, as a symbol's art, and in a repeat of the type or of the symbol.
#[test]
fn a_view_of_only_the_brush_art_along_hanging_glyphs_draws_it() {
    use vectorcraft_doc::{Appearance, RepeatKind, RepeatSpec, Symbol, TileType};
    let mut d = Document::new(400.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 44.0;
    vectorcraft_brush::store(&mut d, &lib);
    let mut t = TextObject::point(Point::new(0.0, 0.0), "Plan A", CharStyle { size: 20.0, ..Default::default() });
    t.xf = Affine::IDENTITY;
    t.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(300.0, 10.0, 390.0, 60.0)) };
    t.para.left_indent = -20.0;
    t.cached_bounds = None;
    let mut text = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::rgb(1.0, 0.0, 0.0)), 1.0);
    stroke.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    text.appearance = stroke.into();
    let text = Arc::new(text);
    let kind = RepeatKind::Grid { h_spacing: 0.0, v_spacing: 0.0, rows: 1, cols: 1, grid_type: TileType::Grid, flip_rows: false, flip_cols: false };
    d.symbols.push(Symbol { dynamic: false, name: "Type".into(), art: text.clone() });
    let symbol = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY });
    let repeat = |id, source| Node::new(id, NodeKind::Repeat(RepeatSpec { kind: kind.clone(), source: vec![source] }));
    let objects = [
        ("type", (*text).clone()),
        ("group", Node::group(d.alloc_id(), vec![text.clone()])),
        ("symbol", symbol.clone()),
        ("repeat", repeat(d.alloc_id(), text)),
        ("repeat of the symbol", repeat(d.alloc_id(), Arc::new(symbol))),
    ];
    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let layer = d.layers[0].id;
    for (what, n) in objects {
        let mut d = d.clone();
        d.insert(Some(layer), 0, n).unwrap();
        // The letters start about 18 pt left of the frame and the nib paints 22 pt past them. The
        // view ends 36 pt left of the frame.
        let view = Renderer::new().render(&d, 10, 20, Affine::translate((-254.0, -10.0)), &opts);
        let p = view.pixel(9, 10);
        assert!(p[0] > 200 && p[1] < 100, "{what}: {p:?}");
    }
}

/// The miter spike of a character stroke in an inline graphic of other type is drawn when only the
/// spike is in view.
#[test]
fn an_inline_graphics_character_stroke_keeps_its_miter_spike_in_a_view() {
    use vectorcraft_doc::{InlineArt, Symbol, TextRun};

    let _adding = crate::tests_fontchange::adding_fonts();
    let style = CharStyle { stroke: Paint::solid(Color::BLACK), stroke_width: 8.0, stroke_miter_limit: 10.0, ..Default::default() };
    let wedge = vectorcraft_text::test_fonts::wedge_type(Point::new(40.0, 100.0), style).unwrap();
    let mut d = Document::new(f64::from(SIZE), f64::from(SIZE));
    let art = Node::new(d.alloc_id(), NodeKind::Text(Box::new(wedge)));
    d.symbols.push(Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(art) });
    // At its natural size the art's box, stroke weight included, starts at the type's origin, so the
    // tip is at x 110 and the spike's point at about x 138.
    let art = d.inline_art_bounds("Wedge").unwrap();
    let mut t = TextObject::point(Point::new(art.x0, 100.0), "", CharStyle::default());
    t.runs = vec![TextRun::inline(InlineArt::new("Wedge"), CharStyle { size: art.height(), ..Default::default() })];
    assert!(d.resolve_text_inline(&mut t));
    t.cached_bounds = Some(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t).bounds);
    let host = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
    let visual = host.visual_bounds_with(&d.symbol_boxes()).unwrap();
    assert!(visual.x1 < 120.0, "the spike is outside the type's visual bounds: {visual:?}");
    let layer = d.layers[0].id;
    d.insert(Some(layer), 0, host).unwrap();

    let opts = RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() };
    let mut renderer = Renderer::new();
    // A miter limit of 1 cuts the spike off, which leaves the art's visual bounds as they are. The
    // renderer measures the type again when the symbol's art changes.
    for limit in [1.0, 10.0] {
        let NodeKind::Text(wedge) = &mut Arc::make_mut(&mut d.symbols[0].art).kind else { panic!("expected type") };
        wedge.runs[0].style.stroke_miter_limit = limit;
        let view = renderer.render(&d, 20, SIZE, Affine::translate((-120.0, 0.0)), &opts);
        let spike = (0..SIZE).any(|y| dark(&view, 5, y));
        assert_eq!(spike, limit > 1.0, "a view that holds only the spike, miter limit {limit}");
    }
}
