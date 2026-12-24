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

#[test]
fn character_and_object_strokes_follow_the_outside_of_overlapping_glyph_contours() {
    use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

    let mut outline = BezPath::new();
    // An original H with a crossbar whose ends sit inside the two stems.
    for rect in [Rect::new(80.0, 0.0, 210.0, 700.0), Rect::new(490.0, 0.0, 620.0, 700.0), Rect::new(170.0, 280.0, 530.0, 420.0)] {
        outline.extend(rect.to_path(0.1).iter());
    }
    let family = "Stroke Contour Test";
    let info = FileFontInfo {
        family: family.into(),
        style: "Regular".into(),
        postscript: "StrokeContourTest-Regular".into(),
        ascent: 800.0,
        descent: -200.0,
        ..Default::default()
    };
    let font = build_file_font(&info, &[FileGlyph { ch: 'H', outline, advance: 700.0 }]).unwrap();
    let _adding = crate::tests_fontchange::adding_fonts();
    assert!(FontDb::global().add_font(font) > 0);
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
/// the type itself. Bounds of the drawn art, and type that stays in its box, get no such room.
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
        for (name, n) in &objects {
            let visual = n.visual_bounds_with(&symbols).unwrap();
            let culled = crate::fx::cull_bounds(&symbols, n).unwrap();
            if spikes {
                let grown = visual.inflate(room - 1e-6, room - 1e-6);
                assert!(culled.contains_rect(grown), "{name}: {culled:?} leaves the type's {room} pt past {visual:?}");
            } else if matches!(n.kind, NodeKind::SymbolInstance { .. } | NodeKind::Group { .. } | NodeKind::Envelope { .. }) {
                assert_eq!(culled, visual, "{name}: type that stays in its box adds no room");
            }
            if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                assert_eq!(crate::bounds::drawn_bounds_with(&symbols, n), Some(visual), "{name}: the drawn art is measured without the room");
            }
        }
    }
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
